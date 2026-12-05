use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use datamile_logic::{EvaluatedEntity, LogicManifest, SortKey, SortSection};
use datamile_lua_stdlib::serialize_options;
use mlua::{Lua, LuaSerdeExt, Table};
use serde::de::DeserializeOwned;

use crate::config::{
    ActionCtx, ActionDeclarations, ActionMap, DomainConfig, InterfaceDef,
};
use crate::lua_state::{CompileGuard, EngineState};

const LUA_CORE: &str = include_str!("core.lua");
const LUA_CONFIG: &str = include_str!("config.lua");
const LUA_LOGIC: &str = include_str!("logic.lua");

/// The one Datamile Lua host: `config`, `interface`, `action`, the logic units
/// and the `d.media` schema DSL.
///
/// The VM owns the `mlua::Lua` privately. A caller inside this crate reads it
/// through the field; nothing outside `datamile-media` can touch Lua types.
pub struct MediaVm {
    pub(crate) lua: Lua,
}

#[derive(Debug)]
pub(crate) struct EvaluatedDomainData {
    pub config: DomainConfig,
    pub interfaces: HashMap<String, InterfaceDef>,
    pub actions: ActionDeclarations,
    pub dependencies: Vec<PathBuf>,
    pub manifest: LogicManifest,
}

impl MediaVm {
    /// Builds a VM whose object readers cache under the default user cache.
    pub(crate) fn new() -> Result<Self> {
        Self::with_cache_root(datamile_fs::expand_path(crate::config::DEFAULT_CACHE_DIR))
    }

    /// Builds a VM whose object readers cache under `cache_root`.
    ///
    /// The whole DSL is installed here: `init.lua` may declare logic units and
    /// media roots, and the native readers must exist before it runs.
    pub(crate) fn with_cache_root(cache_root: PathBuf) -> Result<Self> {
        let lua = Lua::new();
        lua.set_app_data(EngineState::new(cache_root));

        datamile_lua_stdlib::install(&lua).map_err(|e| anyhow::anyhow!("{e}"))?;
        datamile_lua_stdlib::enable_memo(&lua);
        crate::lua_state::install_hooks(&lua)?;

        let vm = Self { lua };

        for (name, script) in [
            ("core.lua", LUA_CORE),
            ("config.lua", LUA_CONFIG),
            ("logic.lua", LUA_LOGIC),
            ("media.lua", crate::state::MEDIA_LUA),
            ("compile_root.lua", crate::state::COMPILE_ROOT_LUA),
        ] {
            vm.load_extension(name, script)?;
        }
        crate::lua_bridge::register_native_helpers(&vm)?;

        Ok(vm)
    }

    /// Attaches a domain script (e.g. an album compiler) before `init.lua` runs.
    pub(crate) fn load_extension(&self, name: &str, script: &str) -> Result<()> {
        self.exec_chunk(script, name)
            .context(format!("Failed to load {name}"))
    }

    pub(crate) fn evaluate_config(&self, path: &Path) -> Result<EvaluatedDomainData> {
        let content = std::fs::read_to_string(path)
            .context(format!("Failed to read {}", path.display()))?;

        if let Some(parent) = path.parent() {
            self.append_package_path(parent)?;
            self.registry()?
                .set("config_dir", parent.to_string_lossy().to_string())
                .map_err(|e| anyhow::anyhow!("{e}"))?;
        }

        let name = path.to_string_lossy();
        self.exec_user_chunk(&content, &name)
            .context("Failed to execute init.lua")?;

        let mut config: DomainConfig = self.call_global("__DATAMILE_GET_CONFIG")?;
        config.mpd = config.mpd.with_env_overrides();
        config.server.validate().map_err(anyhow::Error::msg)?;

        let config_dir = path.parent().unwrap_or_else(|| Path::new("."));
        self.set_cache_root(config.storage.cache_root(config_dir));

        let interfaces: HashMap<String, InterfaceDef> =
            self.call_global("__DATAMILE_GET_INTERFACES")?;
        let actions: ActionDeclarations = self.call_global("__DATAMILE_GET_ACTIONS")?;
        let mut manifest: LogicManifest =
            self.call_global("__DATAMILE_GET_LOGIC_MANIFEST")?;
        manifest.normalize();

        let mut dependencies: Vec<PathBuf> =
            self.take_dependencies().into_iter().collect();
        dependencies.sort();

        // Everything the config declared is now known, so a compile that adds
        // a global by accident can be told apart from the config's own globals.
        self.config_loaded()?;

        Ok(EvaluatedDomainData {
            config,
            interfaces,
            actions,
            dependencies,
            manifest,
        })
    }

    pub fn execute_interface(&self, name: &str, ctx: &serde_json::Value) -> Result<()> {
        self.run_registered("interfaces", "Interface", name, ctx)
    }

    pub fn execute_action(&self, name: &str, ctx: &ActionCtx) -> Result<()> {
        self.run_registered("actions", "Action", name, ctx)
    }

    /// Runs one action for every target, in order, on this VM.
    ///
    /// One VM runs the whole batch, so `init.lua` is evaluated once for the
    /// batch instead of once per target. A failing target does not stop the
    /// rest: the caller gets one result per target, in the same order.
    #[must_use]
    pub fn execute_actions(&self, name: &str, targets: &[ActionCtx]) -> Vec<Result<()>> {
        targets
            .iter()
            .map(|ctx| self.execute_action(name, ctx))
            .collect()
    }

    /// Runs one registered interface or action by name.
    fn run_registered<T: serde::Serialize>(
        &self,
        registry_key: &str,
        label: &str,
        name: &str,
        ctx: &T,
    ) -> Result<()> {
        let registry = self.registry()?;
        let entries: Table = registry
            .get(registry_key)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let entry: Table = entries.get(name).map_err(|_| {
            anyhow::anyhow!("{label} '{name}' is not declared in configuration.")
        })?;
        let run_fn: mlua::Function = entry
            .get("run")
            .map_err(|_| anyhow::anyhow!("{label} '{name}' has no run function."))?;

        let lua_ctx = self.encode(ctx)?;
        run_fn.call::<()>(lua_ctx).map_err(|e| {
            anyhow::anyhow!("Error executing {} '{name}': {e}", label.to_lowercase())
        })?;

        Ok(())
    }

    /// Builds the client-facing action map by evaluating every `label` and
    /// `description` callback for each validated media type.
    pub(crate) fn resolve_actions(
        &self,
        declarations: &ActionDeclarations,
    ) -> Result<ActionMap> {
        let resolve_fn: mlua::Function = self
            .lua
            .globals()
            .get("__DATAMILE_RESOLVE_ACTIONS")
            .map_err(|e| anyhow::anyhow!("{e}"))?;

        let lua_declarations = self.encode(declarations)?;
        let resolved: mlua::Value = resolve_fn
            .call(lua_declarations)
            .map_err(|e| anyhow::anyhow!("{e}"))?;

        self.decode(resolved)
    }

    /// Runs `logic.lua` against one entity payload.
    ///
    /// The payload is serialized straight into Lua, so a caller holding typed
    /// data never builds an intermediate JSON tree.
    pub fn evaluate_logic<E: serde::Serialize>(
        &self,
        media_type: &str,
        entity: &E,
    ) -> Result<EvaluatedEntity> {
        let eval_fn: mlua::Function = self
            .lua
            .globals()
            .get("__DATAMILE_EVALUATE_LOGIC")
            .map_err(|e| anyhow::anyhow!("{e}"))?;

        let lua_entity = self.encode(entity)?;
        let res: mlua::Table = eval_fn
            .call((media_type, lua_entity))
            .map_err(|e| anyhow::anyhow!("{e}"))?;

        Ok(EvaluatedEntity {
            libraries: true_names(&res, "libraries")?,
            filters: true_names(&res, "filters")?,
            shelves: true_names(&res, "shelves")?,
            groupers: grouper_names(&res)?,
            orders: sort_section(&res, SortSection::Orders)?,
            shelf_sorts: sort_section(&res, SortSection::ShelfSorts)?,
        })
    }

    /// Runs Phase 1 discovery for one media root and returns the selected
    /// paths as text.
    pub(crate) fn select_media_roots(
        &self,
        media_type: &str,
        init: &Path,
    ) -> Result<Vec<String>> {
        let select_fn: mlua::Function = self
            .lua
            .globals()
            .get("__DATAMILE_MEDIA_SELECT")
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let selected: mlua::Value = select_fn
            .call((media_type, init.to_string_lossy()))
            .map_err(|e| anyhow::anyhow!("{e}"))?;

        self.decode(selected)
            .context("select must return a list of paths")
    }

    /// Sets the cache root the object readers use.
    pub(crate) fn set_cache_root(&self, cache_root: PathBuf) {
        crate::lua_state::installed_state_mut(&self.lua).set_cache_root(cache_root);
    }

    /// Adds `dir` to the Lua module search path.
    pub(crate) fn append_package_path(&self, dir: &Path) -> Result<()> {
        let package: Table = self
            .lua
            .globals()
            .get("package")
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let current: String = package.get("path").map_err(|e| anyhow::anyhow!("{e}"))?;
        let updated = format!("{current};{}/?.lua", dir.display());
        package
            .set("path", updated)
            .map_err(|e| anyhow::anyhow!("{e}"))
    }

    /// Runs one of the domain's own scripts, in the real globals.
    pub(crate) fn exec_chunk(&self, code: &str, name: &str) -> Result<()> {
        self.lua
            .load(code)
            .set_name(name)
            .exec()
            .map_err(|e| anyhow::anyhow!("{e}"))
    }

    /// Runs a chunk from the config itself, inside the isolated user
    /// environment.
    ///
    /// `init.lua` and every file it loads must run there: what the config
    /// writes is config state, and what a hook writes must not reach the next
    /// entity.
    pub(crate) fn exec_user_chunk(&self, code: &str, name: &str) -> Result<()> {
        datamile_lua_stdlib::exec_in_env(&self.lua, code, name)
            .map_err(|e| anyhow::anyhow!("{e}"))
    }

    /// Takes every dependency recorded since the last call.
    ///
    /// The state always exists: `with_cache_root` installs it, and nothing
    /// removes it. An empty set therefore means "no dependency recorded", not
    /// "no VM state", so a missing state must fail loudly instead of looking
    /// like a hook that read nothing.
    #[must_use]
    pub(crate) fn take_dependencies(&self) -> std::collections::HashSet<PathBuf> {
        crate::lua_state::installed_state_mut(&self.lua).take_dependencies()
    }

    /// Drops every dependency recorded since the last call, without returning
    /// the set.
    ///
    /// A compile starts from a clean dependency set. The caller does not read
    /// the previous set, so nothing is returned.
    pub(crate) fn clear_dependencies(&self) {
        crate::lua_state::installed_state_mut(&self.lua).clear_dependencies();
    }

    /// Drops every memoized reader result, so the next entity reads fresh
    /// files.
    pub(crate) fn clear_entity_memo(&self) {
        datamile_lua_stdlib::clear_memo(&self.lua);
    }

    /// Makes the globals `init.lua` wrote the baseline every hook overlays.
    ///
    /// A hook still reads them, but nothing it writes lands there.
    pub(crate) fn config_loaded(&self) -> Result<()> {
        datamile_lua_stdlib::promote_env_baseline(&self.lua)
            .map_err(|e| anyhow::anyhow!("{e}"))
    }

    /// Drops every global the previous entity's hooks wrote.
    pub(crate) fn clear_entity_env(&self) -> Result<()> {
        datamile_lua_stdlib::reset_env_overlay(&self.lua)
            .map_err(|e| anyhow::anyhow!("{e}"))
    }

    /// Starts a compile scope on this VM.
    pub(crate) fn compile_guard(&self) -> Result<CompileGuard> {
        self.lua
            .app_data_ref::<EngineState>()
            .map(|state| state.compile_guard())
            .context("EngineState is not initialized")
    }

    pub(crate) fn encode<T: serde::Serialize>(&self, value: &T) -> Result<mlua::Value> {
        self.lua
            .to_value_with(value, serialize_options())
            .map_err(|e| anyhow::anyhow!("{e}"))
    }

    pub(crate) fn decode<T: DeserializeOwned>(&self, value: mlua::Value) -> Result<T> {
        self.lua
            .from_value(value)
            .map_err(|e| anyhow::anyhow!("{e}"))
    }

    pub(crate) fn call_global<T: DeserializeOwned>(&self, fn_name: &str) -> Result<T> {
        let func: mlua::Function = self
            .lua
            .globals()
            .get(fn_name)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let value: mlua::Value = func.call(()).map_err(|e| anyhow::anyhow!("{e}"))?;

        self.decode(value)
    }

    fn registry(&self) -> Result<Table> {
        self.lua
            .globals()
            .get("REGISTRY")
            .map_err(|e| anyhow::anyhow!("{e}"))
    }
}

/// One logic section, when the Lua result carries it.
///
/// The logic script always writes all six sections, but a caller that swaps the
/// script must not lose an entity because a section is absent.
fn optional_table(res: &Table, field: &str) -> Result<Option<Table>> {
    match res
        .get::<mlua::Value>(field)
        .map_err(|e| anyhow::anyhow!("{e}"))?
    {
        mlua::Value::Table(table) => Ok(Some(table)),
        mlua::Value::Nil => Ok(None),
        other => Err(anyhow::anyhow!(
            "{field} must be a table, got {}",
            other.type_name()
        )),
    }
}

/// The names a boolean section turned on.
///
/// A hook that returns `false` or `nil` for a unit keeps it out of the set, so
/// the caches only ever read names that matched.
fn true_names(res: &Table, field: &str) -> Result<BTreeSet<String>> {
    let Some(table) = optional_table(res, field)? else {
        return Ok(BTreeSet::new());
    };
    let mut names = BTreeSet::new();

    for pair in table.pairs::<String, mlua::Value>() {
        let (name, value) = pair.map_err(|e| anyhow::anyhow!("{e}"))?;
        if matches!(value, mlua::Value::Boolean(true)) {
            names.insert(name);
        }
    }

    Ok(names)
}

/// The bucket names every grouper returned.
///
/// The Lua hook already renders each value as text and wraps a scalar in a
/// list, so this reads one list of strings per grouper.
fn grouper_names(res: &Table) -> Result<HashMap<String, Vec<String>>> {
    let Some(table) = optional_table(res, "groupers")? else {
        return Ok(HashMap::new());
    };
    let mut groupers = HashMap::new();

    for pair in table.pairs::<String, Table>() {
        let (name, list) = pair.map_err(|e| anyhow::anyhow!("{e}"))?;
        let mut names = Vec::new();
        for item in list.sequence_values::<String>() {
            names.push(item.map_err(|e| anyhow::anyhow!("{e}"))?);
        }
        groupers.insert(name, names);
    }

    Ok(groupers)
}

/// The sort keys one section declared, keyed by unit name.
fn sort_section(res: &Table, section: SortSection) -> Result<HashMap<String, SortKey>> {
    let Some(table) = optional_table(res, section.field())? else {
        return Ok(HashMap::new());
    };
    let mut extracted = HashMap::new();

    for pair in table.pairs::<String, mlua::Value>() {
        let (key, value) = pair.map_err(|e| anyhow::anyhow!("{e}"))?;
        let owner = format!("{} '{key}'", section.unit());
        extracted.insert(key, crate::lua_sort::lua_to_sort_key(&value, &owner)?);
    }

    Ok(extracted)
}
