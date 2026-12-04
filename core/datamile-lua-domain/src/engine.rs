use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use datamile_lua_stdlib::serialize_options;
use mlua::{Lua, LuaSerdeExt, Table};
use serde::de::DeserializeOwned;

use crate::config::{
    ActionCtx, ActionDeclarations, ActionMap, DomainConfig, InterfaceDef,
};
use crate::logic::LogicManifest;
use crate::sort::SortSection;
use crate::state::{CompileGuard, EngineState};

const LUA_CORE: &str = include_str!("core.lua");
const LUA_CONFIG: &str = include_str!("config.lua");
const LUA_LOGIC: &str = include_str!("logic.lua");

const DEFAULT_CACHE_ROOT: &str = "~/.cache/datamile";

/// The media-agnostic Datamile Lua API: `config`, `interface`, `action`,
/// `filter`, `grouper`, `order`, `library`, `shelf`, `cabinet`.
///
/// The engine owns the one VM and every method that talks to it. A caller
/// reads the VM through the `lua` field only when it needs a raw global, which
/// keeps the host wiring in this crate.
pub struct DomainLuaEngine {
    pub lua: Lua,
}

pub struct EvaluatedDomainData {
    pub config: DomainConfig,
    pub interfaces: HashMap<String, InterfaceDef>,
    pub actions: ActionDeclarations,
    pub dependencies: Vec<PathBuf>,
    pub manifest: LogicManifest,
}

impl DomainLuaEngine {
    pub fn new() -> Result<Self> {
        Self::with_cache_root(datamile_fs::expand_path(DEFAULT_CACHE_ROOT))
    }

    /// Builds a VM whose object readers cache under `cache_root`.
    ///
    /// `new` uses the default user cache; a caller that already resolved a
    /// cache root, such as the config's `storage.cache`, passes it here.
    pub fn with_cache_root(cache_root: PathBuf) -> Result<Self> {
        let lua = Lua::new();
        lua.set_app_data(EngineState::new(cache_root));

        datamile_lua_stdlib::install(&lua).map_err(|e| anyhow::anyhow!("{e}"))?;
        datamile_lua_stdlib::enable_memo(&lua);
        crate::state::install_hooks(&lua)?;

        let engine = Self { lua };

        for (name, script) in [
            ("core.lua", LUA_CORE),
            ("config.lua", LUA_CONFIG),
            ("logic.lua", LUA_LOGIC),
        ] {
            engine.load_extension(name, script)?;
        }

        Ok(engine)
    }

    /// Attaches a domain script (e.g. an album compiler) before `init.lua` runs.
    pub fn load_extension(&self, name: &str, script: &str) -> Result<()> {
        self.exec_chunk(script, name)
            .context(format!("Failed to load {name}"))
    }

    pub fn evaluate_config(&self, path: &Path) -> Result<EvaluatedDomainData> {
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
        let resolved_cache = if config.storage.cache.is_empty() {
            datamile_fs::expand_path(DEFAULT_CACHE_ROOT)
        } else {
            datamile_fs::resolve_path(&config.storage.cache, config_dir)
        };
        self.set_cache_root(resolved_cache);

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
        let registry = self.registry()?;
        let interfaces: Table = registry
            .get("interfaces")
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let interface_entry: Table = interfaces.get(name).map_err(|_| {
            anyhow::anyhow!("Interface '{name}' is not declared in configuration.")
        })?;
        let run_fn: mlua::Function = interface_entry
            .get("run")
            .map_err(|_| anyhow::anyhow!("Interface '{name}' has no run function."))?;

        let lua_ctx = self.to_value(ctx)?;
        run_fn
            .call::<()>(lua_ctx)
            .map_err(|e| anyhow::anyhow!("Error executing interface '{name}': {e}"))?;

        Ok(())
    }

    pub fn execute_action(&self, name: &str, ctx: &ActionCtx) -> Result<()> {
        let registry = self.registry()?;
        let actions: Table = registry
            .get("actions")
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let action_entry: Table = actions.get(name).map_err(|_| {
            anyhow::anyhow!("Action '{name}' is not declared in configuration.")
        })?;
        let run_fn: mlua::Function = action_entry
            .get("run")
            .map_err(|_| anyhow::anyhow!("Action '{name}' has no run function."))?;

        let lua_ctx = self.to_value(ctx)?;
        run_fn
            .call::<()>(lua_ctx)
            .map_err(|e| anyhow::anyhow!("Error executing action '{name}': {e}"))?;

        Ok(())
    }

    /// Builds the client-facing action map by evaluating every `label` and
    /// `description` callback for each validated media type.
    pub fn resolve_actions(
        &self,
        declarations: &ActionDeclarations,
    ) -> Result<ActionMap> {
        let resolve_fn: mlua::Function = self
            .lua
            .globals()
            .get("__DATAMILE_RESOLVE_ACTIONS")
            .map_err(|e| anyhow::anyhow!("{e}"))?;

        let lua_declarations = self.to_value(declarations)?;
        let resolved: mlua::Value = resolve_fn
            .call(lua_declarations)
            .map_err(|e| anyhow::anyhow!("{e}"))?;

        self.from_value(resolved)
    }

    /// Runs `logic.lua` against one entity payload.
    ///
    /// The payload is serialized straight into Lua, so a caller holding typed
    /// data never builds an intermediate JSON tree.
    pub fn evaluate_logic<E: serde::Serialize>(
        &self,
        media_type: &str,
        entity: &E,
    ) -> Result<serde_json::Value> {
        let eval_fn: mlua::Function = self
            .lua
            .globals()
            .get("__DATAMILE_EVALUATE_LOGIC")
            .map_err(|e| anyhow::anyhow!("{e}"))?;

        let lua_entity = self.to_value(entity)?;
        let res: mlua::Table = eval_fn
            .call((media_type, lua_entity))
            .map_err(|e| anyhow::anyhow!("{e}"))?;

        // Pull sort keys out before the JSON conversion: a sparse Lua tuple
        // (`{ nil, id }`) has no JSON array shape on its own, so converting it
        // here keeps the `null` slots in place and fails on bad shapes early.
        let orders = take_sort_section(&res, SortSection::Orders)?;
        let shelf_sorts = take_sort_section(&res, SortSection::ShelfSorts)?;

        let mut result: serde_json::Value = self.from_value(mlua::Value::Table(res))?;
        let object = result
            .as_object_mut()
            .ok_or_else(|| anyhow::anyhow!("Logic result is not a table"))?;
        object.insert(
            SortSection::Orders.field().to_string(),
            serde_json::Value::Object(orders),
        );
        object.insert(
            SortSection::ShelfSorts.field().to_string(),
            serde_json::Value::Object(shelf_sorts),
        );

        Ok(result)
    }

    /// Sets the cache root the object readers use.
    pub fn set_cache_root(&self, cache_root: PathBuf) {
        if let Some(mut state) = self.lua.app_data_mut::<EngineState>() {
            state.set_cache_root(cache_root);
        } else {
            self.lua.set_app_data(EngineState::new(cache_root));
        }
    }

    /// Adds `dir` to the Lua module search path.
    pub fn append_package_path(&self, dir: &Path) -> Result<()> {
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
    pub fn exec_chunk(&self, code: &str, name: &str) -> Result<()> {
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
    pub fn exec_user_chunk(&self, code: &str, name: &str) -> Result<()> {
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
    pub fn take_dependencies(&self) -> std::collections::HashSet<PathBuf> {
        let mut state = self
            .lua
            .app_data_mut::<EngineState>()
            .expect("DomainLuaEngine always installs an EngineState");

        state.take_dependencies()
    }

    /// Drops every dependency recorded since the last call, without returning
    /// the set.
    ///
    /// A compile starts from a clean dependency set. The caller does not read
    /// the previous set, so this avoids discarding a `#[must_use]` value.
    pub fn clear_dependencies(&self) {
        let mut state = self
            .lua
            .app_data_mut::<EngineState>()
            .expect("DomainLuaEngine always installs an EngineState");

        state.clear_dependencies();
    }

    /// Drops every memoized reader result, so the next entity reads fresh
    /// files.
    pub fn clear_entity_memo(&self) {
        datamile_lua_stdlib::clear_memo(&self.lua);
    }

    /// Makes the globals `init.lua` wrote the baseline every hook overlays.
    ///
    /// A hook still reads them, but nothing it writes lands there.
    pub fn config_loaded(&self) -> Result<()> {
        datamile_lua_stdlib::promote_env_baseline(&self.lua)
            .map_err(|e| anyhow::anyhow!("{e}"))
    }

    /// Drops every global the previous entity's hooks wrote.
    pub fn clear_entity_env(&self) -> Result<()> {
        datamile_lua_stdlib::reset_env_overlay(&self.lua)
            .map_err(|e| anyhow::anyhow!("{e}"))
    }

    /// Starts a compile scope on this VM.
    pub fn compile_guard(&self) -> Result<CompileGuard> {
        self.lua
            .app_data_ref::<EngineState>()
            .map(|state| state.compile_guard())
            .context("EngineState is not initialized")
    }

    pub fn to_value<T: serde::Serialize>(&self, value: &T) -> Result<mlua::Value> {
        self.lua
            .to_value_with(value, serialize_options())
            .map_err(|e| anyhow::anyhow!("{e}"))
    }

    pub fn from_value<T: DeserializeOwned>(&self, value: mlua::Value) -> Result<T> {
        self.lua
            .from_value(value)
            .map_err(|e| anyhow::anyhow!("{e}"))
    }

    pub fn call_global<T: DeserializeOwned>(&self, fn_name: &str) -> Result<T> {
        let func: mlua::Function = self
            .lua
            .globals()
            .get(fn_name)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let value: mlua::Value = func.call(()).map_err(|e| anyhow::anyhow!("{e}"))?;

        self.from_value(value)
    }

    fn registry(&self) -> Result<Table> {
        self.lua
            .globals()
            .get("REGISTRY")
            .map_err(|e| anyhow::anyhow!("{e}"))
    }
}

/// Converts one sort section to JSON through the shared sort module and removes
/// it from the Lua result.
fn take_sort_section(
    res: &Table,
    section: SortSection,
) -> Result<serde_json::Map<String, serde_json::Value>> {
    let field = section.field();
    let table: Table = res.get(field).map_err(|e| anyhow::anyhow!("{e}"))?;
    let mut extracted = serde_json::Map::new();

    for pair in table.pairs::<String, mlua::Value>() {
        let (key, value) = pair.map_err(|e| anyhow::anyhow!("{e}"))?;
        let owner = format!("{} '{key}'", section.unit());
        let sort_key = crate::sort::lua_to_sort_key(&value, &owner)?;
        let json = serde_json::to_value(sort_key)?;
        extracted.insert(key, json);
    }

    res.set(field, mlua::Value::Nil)
        .map_err(|e| anyhow::anyhow!("{e}"))?;

    Ok(extracted)
}
