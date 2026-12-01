use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{Context, Result};
use datamile_lua::LuaRuntime;
use mlua::Table;

use crate::config::{
    ActionCtx, ActionDeclarations, ActionMap, DomainConfig, InterfaceDef,
};
use crate::logic::LogicManifest;
use crate::sort::SortSection;

const LUA_CORE: &str = include_str!("core.lua");
const LUA_CONFIG: &str = include_str!("config.lua");
const LUA_LOGIC: &str = include_str!("logic.lua");

const DEFAULT_CACHE_ROOT: &str = "~/.cache/datamile";

/// Config directory passed on the command line. Process-wide because the server
/// re-loads the config on file changes, long after main parsed the arguments.
static CONFIG_DIR: OnceLock<PathBuf> = OnceLock::new();

pub fn set_config_dir(dir: PathBuf) {
    let _ = CONFIG_DIR.set(dir);
}

pub fn resolve_config_path() -> Result<PathBuf> {
    let env_dir = std::env::var_os("DATAMILE_CONFIG_PATH").map(PathBuf::from);
    let home_init = dirs::home_dir().map(|h| h.join(".config/datamile/init.lua"));
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));

    datamile_lua::resolve_config(
        CONFIG_DIR.get().map(PathBuf::as_path),
        env_dir.as_deref(),
        home_init.as_deref(),
        &cwd,
    )?
    .ok_or_else(|| anyhow::anyhow!("Could not locate init.lua"))
}

/// The media-agnostic Datamile Lua API: `config`, `interface`, `action`,
/// `filter`, `grouper`, `order`, `library`, `shelf`, `cabinet`.
pub struct DomainLuaEngine {
    pub runtime: LuaRuntime,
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
        let runtime =
            LuaRuntime::with_cache_root(datamile_fs::expand_path(DEFAULT_CACHE_ROOT))?;
        let engine = Self { runtime };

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
        self.runtime
            .exec_chunk(script, name)
            .context(format!("Failed to load {name}"))
    }

    pub fn evaluate_config(&self, path: &Path) -> Result<EvaluatedDomainData> {
        let content = std::fs::read_to_string(path)
            .context(format!("Failed to read {}", path.display()))?;

        if let Some(parent) = path.parent() {
            self.runtime.append_package_path(parent)?;
            self.registry()?
                .set("config_dir", parent.to_string_lossy().to_string())
                .map_err(|e| anyhow::anyhow!("{e}"))?;
        }

        let name = path.to_string_lossy();
        self.runtime
            .exec_chunk(&content, &name)
            .context("Failed to execute init.lua")?;

        let mut config: DomainConfig =
            self.runtime.call_global("__DATAMILE_GET_CONFIG")?;
        config.mpd = config.mpd.with_env_overrides();
        config.server.validate().map_err(anyhow::Error::msg)?;

        let config_dir = path.parent().unwrap_or_else(|| Path::new("."));
        let resolved_cache = if config.storage.cache.is_empty() {
            datamile_fs::expand_path(DEFAULT_CACHE_ROOT)
        } else {
            datamile_fs::resolve_path(&config.storage.cache, config_dir)
        };
        self.runtime.set_cache_root(resolved_cache);

        let interfaces: HashMap<String, InterfaceDef> =
            self.runtime.call_global("__DATAMILE_GET_INTERFACES")?;
        let actions: ActionDeclarations =
            self.runtime.call_global("__DATAMILE_GET_ACTIONS")?;
        let mut manifest: LogicManifest =
            self.runtime.call_global("__DATAMILE_GET_LOGIC_MANIFEST")?;
        manifest.normalize();

        let mut dependencies: Vec<PathBuf> =
            self.runtime.take_dependencies().into_iter().collect();
        dependencies.sort();

        // Everything the config declared is now known, so a compile that adds
        // a global by accident can be told apart from the config's own globals.
        self.runtime.capture_globals()?;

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

        let lua_ctx = self.runtime.to_value(ctx)?;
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

        let lua_ctx = self.runtime.to_value(ctx)?;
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
            .runtime
            .lua
            .globals()
            .get("__DATAMILE_RESOLVE_ACTIONS")
            .map_err(|e| anyhow::anyhow!("{e}"))?;

        let lua_declarations = self.runtime.to_value(declarations)?;
        let resolved: mlua::Value = resolve_fn
            .call(lua_declarations)
            .map_err(|e| anyhow::anyhow!("{e}"))?;

        self.runtime.from_value(resolved)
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
            .runtime
            .lua
            .globals()
            .get("__DATAMILE_EVALUATE_LOGIC")
            .map_err(|e| anyhow::anyhow!("{e}"))?;

        let lua_entity = self.runtime.to_value(entity)?;
        let res: mlua::Table = eval_fn
            .call((media_type, lua_entity))
            .map_err(|e| anyhow::anyhow!("{e}"))?;

        // Pull sort keys out before the JSON conversion: a sparse Lua tuple
        // (`{ nil, id }`) has no JSON array shape on its own, so converting it
        // here keeps the `null` slots in place and fails on bad shapes early.
        let orders = take_sort_section(&res, SortSection::Orders)?;
        let shelf_sorts = take_sort_section(&res, SortSection::ShelfSorts)?;

        let mut result: serde_json::Value =
            self.runtime.from_value(mlua::Value::Table(res))?;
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

    fn registry(&self) -> Result<Table> {
        self.runtime
            .lua
            .globals()
            .get("REGISTRY")
            .map_err(|e| anyhow::anyhow!("{e}"))
    }
}

pub struct ResolvedDomainConfig {
    pub config: DomainConfig,
    pub interfaces: HashMap<String, InterfaceDef>,
    pub actions: ActionMap,
    pub dependencies: Vec<PathBuf>,
    pub manifest: LogicManifest,
    pub path: PathBuf,
}

impl ResolvedDomainConfig {
    pub fn load() -> Result<Self> {
        Self::load_with_extensions(&[])
    }

    pub fn load_with_extensions(extensions: &[(&str, &str)]) -> Result<Self> {
        let path = resolve_config_path()?;
        let config_dir = path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        let engine = DomainLuaEngine::new()?;
        for (name, script) in extensions {
            engine.load_extension(name, script)?;
        }

        let mut evaluated = engine.evaluate_config(&path)?;
        let actions = engine.resolve_actions(&evaluated.actions)?;

        if !evaluated.config.storage.cache.is_empty() {
            evaluated.config.storage.cache =
                resolve_against(&evaluated.config.storage.cache, &config_dir);
        }
        if !evaluated.config.storage.state.is_empty() {
            evaluated.config.storage.state =
                resolve_against(&evaluated.config.storage.state, &config_dir);
        }

        let mut dependencies = evaluated.dependencies;
        dependencies.push(path.canonicalize().unwrap_or_else(|_| path.clone()));

        Ok(Self {
            config: evaluated.config,
            interfaces: evaluated.interfaces,
            actions,
            dependencies,
            manifest: evaluated.manifest,
            path,
        })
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

fn resolve_against(path: &str, base: &Path) -> String {
    datamile_fs::resolve_path(path, base)
        .to_string_lossy()
        .to_string()
}

pub fn with_evaluated_domain_vm<F, R>(
    config_path: &Path,
    extensions: &[(&str, &str)],
    f: F,
) -> Result<R>
where
    F: FnOnce(&DomainLuaEngine, EvaluatedDomainData) -> Result<R>,
{
    let engine = DomainLuaEngine::new()?;
    for (name, script) in extensions {
        engine.load_extension(name, script)?;
    }
    let eval = engine.evaluate_config(config_path)?;
    f(&engine, eval)
}
