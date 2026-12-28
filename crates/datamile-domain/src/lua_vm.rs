use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, anyhow};
use datamile_lock::Step;
use datamile_logic::{
    BytecodeChunk, EvaluatedEntity, LogicManifest, PresetDef, PresetRegistry, SortKey,
};
use datamile_stdlib::serialize_options;
use mlua::{Lua, LuaSerdeExt, Table};
use serde::de::DeserializeOwned;

use crate::action::{ActionInput, ActionLock};
use crate::config::{ActionNames, DomainConfig, InterfaceDef};
use crate::lua_state::{CompileGuard, EngineState};
use crate::mpd_action::{MpdHost, clear_mpd_host, install_mpd_host};
use crate::resolve::canonical_config_path;

const LUA_CORE: &str = include_str!("core.lua");
const LUA_CONFIG: &str = include_str!("config.lua");
const LUA_LOGIC: &str = include_str!("logic.lua");

/// The one Datamile Lua host: `config`, `interface`, `action`, the logic units
/// and the `d.media` / `d.node` schema DSL.
///
/// The VM owns the `mlua::Lua` privately. A caller inside this crate reads it
/// through the field; nothing outside `datamile-domain` can touch Lua types.
pub struct MediaVm {
    pub(crate) lua: Lua,
    pub(crate) manifest: Option<LogicManifest>,
    config_dir: Option<PathBuf>,
}

#[derive(Debug)]
pub(crate) struct EvaluatedDomainData {
    pub config: DomainConfig,
    pub config_path: PathBuf,
    pub config_digest: String,
    pub interfaces: HashMap<String, InterfaceDef>,
    pub actions: ActionNames,
    pub dependencies: Vec<PathBuf>,
    pub manifest: LogicManifest,
    pub compiler_jobs: Option<usize>,
}

/// One `d.action` declaration as the Lua registry reports it.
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

        datamile_stdlib::install(&lua)?;
        datamile_stdlib::enable_memo(&lua);
        crate::lua_state::install_hooks(&lua)?;

        let vm = Self {
            lua,
            manifest: None,
            config_dir: None,
        };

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

    pub(crate) fn evaluate_config(&mut self, path: &Path) -> Result<EvaluatedDomainData> {
        self.evaluate_config_with_expected(path, None)
    }

    pub(crate) fn evaluate_config_matching_digest(
        &mut self,
        path: &Path,
        expected_digest: &str,
    ) -> Result<EvaluatedDomainData> {
        self.evaluate_config_with_expected(path, Some(expected_digest))
    }

    fn evaluate_config_with_expected(
        &mut self,
        path: &Path,
        expected_digest: Option<&str>,
    ) -> Result<EvaluatedDomainData> {
        let config_path = canonical_config_path(path)?;
        let config_dir = config_path.parent().unwrap_or_else(|| Path::new("."));
        let config_digest = crate::config_digest(config_dir)
            .context("Failed to compute the configuration digest")?;

        if let Some(expected) = expected_digest
            && config_digest != expected
        {
            anyhow::bail!(
                "configuration digest mismatch for {}",
                config_path.display()
            );
        }

        let content = std::fs::read_to_string(&config_path)
            .context(format!("Failed to read {}", config_path.display()))?;

        let config_dir_text = config_dir.to_str().ok_or_else(|| {
            anyhow!(
                "config directory is not valid UTF-8: {}",
                config_dir.display()
            )
        })?;
        self.append_package_path(config_dir)?;
        self.registry()?
            .set("config_dir", config_dir_text.to_string())?;

        let config_path_text = config_path.to_str().ok_or_else(|| {
            anyhow!("config path is not valid UTF-8: {}", config_path.display())
        })?;
        self.with_working_dir(config_dir, || {
            self.exec_user_chunk(&content, config_path_text)
                .context("Failed to execute init.lua")
        })?;

        let mut config: DomainConfig = self.call_global("__DATAMILE_GET_CONFIG")?;
        config.server.validate().map_err(anyhow::Error::msg)?;
        config
            .mpd
            .canonicalize_music_directory()
            .map_err(anyhow::Error::msg)?;
        let compiler_jobs = config.compiler.validate().map_err(anyhow::Error::msg)?;

        self.set_cache_root(config.storage.cache_root(config_dir));

        let interfaces: HashMap<String, InterfaceDef> =
            self.call_global("__DATAMILE_GET_INTERFACES")?;
        let declared: Vec<String> = self.call_global("__DATAMILE_GET_ACTIONS")?;
        let actions: ActionNames = declared.into_iter().collect();
        let mut manifest: LogicManifest =
            self.call_global("__DATAMILE_GET_LOGIC_MANIFEST")?;
        manifest.normalize();
        manifest.presets = self.read_presets()?;
        let media = crate::schema::read_media_manifest(self)?;
        manifest.validate_reads(&media.roots_order)?;
        let action_names: Vec<String> = actions.iter().cloned().collect();
        manifest.validate_presets(&media.roots_order, &action_names)?;

        let mut dependencies: Vec<PathBuf> =
            self.take_dependencies().into_iter().collect();
        dependencies.sort();

        // Everything the config declared is now known, so a compile that adds
        // a global by accident can be told apart from the config's own globals.
        self.config_loaded()?;
        self.manifest = Some(manifest.clone());
        self.config_dir = Some(config_dir.to_path_buf());

        Ok(EvaluatedDomainData {
            config,
            config_path,
            config_digest,
            interfaces,
            actions,
            dependencies,
            manifest,
            compiler_jobs,
        })
    }

    /// The canonical configuration directory of the loaded configuration.
    fn loaded_config_dir(&self) -> Result<&Path> {
        self.config_dir
            .as_deref()
            .context("the Lua VM has no loaded configuration")
    }

    /// Runs `run` with the VM execution working directory set to `dir`.
    ///
    /// The previous directory is restored after `run`, even when it fails, so a
    /// nested scope cannot leak its base to the caller.
    pub(crate) fn with_working_dir<T>(
        &self,
        dir: &Path,
        run: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let previous = datamile_stdlib::working_dir(&self.lua)?;
        datamile_stdlib::set_working_dir(&self.lua, dir)?;
        let result = run();
        let restored = datamile_stdlib::set_working_dir(&self.lua, &previous);

        match (result, restored) {
            (Ok(value), Ok(())) => Ok(value),
            (Err(error), Ok(())) => Err(error),
            (Ok(_), Err(error)) => Err(error.into()),
            (Err(error), Err(restore)) => Err(error.context(format!(
                "failed to restore the working directory: {restore}"
            ))),
        }
    }

    /// Runs `run` with the execution working directory set to the canonical
    /// configuration directory.
    ///
    /// Interface runs and Logic hooks use this base, so relative `d.fs` calls
    /// and child processes resolve from the configuration.
    fn with_config_dir<T>(&self, run: impl FnOnce() -> Result<T>) -> Result<T> {
        let config_dir = self.loaded_config_dir()?.to_path_buf();

        self.with_working_dir(&config_dir, run)
    }

    /// Reads every `d.preset` declaration from the Lua registry.
    ///
    /// Each definition is decoded on its own, so a bad field error names the
    /// Preset it came from.
    fn read_presets(&self) -> Result<PresetRegistry> {
        let registry = self.registry()?;
        let presets: Table = registry.get("presets")?;
        let mut result = PresetRegistry::default();

        for role_pair in presets.pairs::<String, Table>() {
            let (role, names) = role_pair?;
            for name_pair in names.pairs::<String, mlua::Value>() {
                let (name, value) = name_pair?;
                let def: PresetDef = self
                    .decode(value)
                    .with_context(|| format!("d.preset ['{role}', '{name}']"))?;
                result.insert(role.clone(), name, def);
            }
        }

        Ok(result)
    }

    /// Runs one interface with the canonical configuration directory as its
    /// execution working directory.
    pub fn execute_interface(&self, name: &str, ctx: &serde_json::Value) -> Result<()> {
        let run_fn = self.run_function("interfaces", "Interface", name)?;
        let lua_ctx = self.encode(ctx)?;

        self.with_config_dir(|| {
            run_fn
                .call::<()>(lua_ctx)
                .map_err(anyhow::Error::from)
                .with_context(|| format!("Error executing interface '{name}'"))
        })
    }

    /// Runs one action once over every target in `input` with the MPD host the
    /// caller supplies.
    ///
    /// Each lock becomes one Lua table, and each target keeps a reference to
    /// that table, so two targets in one entity share one table. A bytecode
    /// lock is loaded and called here, once per distinct Entity in the call.
    /// The `d.mpd` table is installed only around this call and removed before
    /// returning, so compile and Logic hooks on the same VM never see it.
    /// `working_dir` is the execution working directory for the run; the caller
    /// passes the canonical configuration directory for daemon Actions and the
    /// canonical CLI process directory for `datamile x`.
    pub fn execute_action_with_host(
        &self,
        name: &str,
        input: &ActionInput,
        host: Option<&Arc<dyn MpdHost>>,
        working_dir: &Path,
    ) -> Result<()> {
        self.clear_entity_env()?;
        let run_fn = self.run_function("actions", "Action", name)?;
        let ctx = self.action_context(input)?;
        let host = host
            .cloned()
            .unwrap_or_else(crate::mpd_action::disabled_host);
        install_mpd_host(&self.lua, &host)?;
        let result = self.with_working_dir(working_dir, || {
            run_fn.call::<()>(ctx).map_err(anyhow::Error::from)
        });
        clear_mpd_host(&self.lua)?;

        result.with_context(|| format!("Error executing action '{name}'"))?;

        Ok(())
    }

    /// Builds the `ctx` table one action run receives.
    ///
    /// `lock` is always the full Lock envelope. `value` is `d.get(lock[media],
    /// steps)`, a reference into that shared lock table. Omitted `steps` and an
    /// empty list both give the whole Entity object.
    fn action_context(&self, input: &ActionInput) -> Result<Table> {
        let mut lock_tables = Vec::with_capacity(input.locks.len());
        for lock in &input.locks {
            let table = match lock {
                ActionLock::Lock(lock) => {
                    let mlua::Value::Table(table) = self.encode(lock)? else {
                        anyhow::bail!("a lock must encode as a table");
                    };
                    table
                }
                ActionLock::Bytecode(chunk) => {
                    let function = self
                        .load_chunk(chunk.bytes())
                        .context("Failed to load the action full-lock chunk")?;
                    let value: mlua::Value = function
                        .call(())
                        .context("Failed to call the action full-lock chunk")?;
                    let mlua::Value::Table(table) = value else {
                        anyhow::bail!("an action full-lock chunk must return a table");
                    };
                    table
                }
            };
            lock_tables.push(table);
        }

        let targets = self.lua.create_table()?;
        for (index, target) in input.targets.iter().enumerate() {
            let lock = lock_table(&lock_tables, target.lock_index)?;
            let entry = self.lua.create_table()?;
            entry.set("media", target.media.clone())?;
            entry.set("id", target.id.clone())?;

            if let Some(steps) = &target.steps {
                let table = self.steps_table(steps)?;
                entry.set("steps", table)?;
            }

            let entity: mlua::Value = lock.get(target.media.as_str())?;
            let value = match &target.steps {
                Some(steps) => walk_steps(entity, steps)?,
                None => entity,
            };
            entry.set("lock", lock.clone())?;
            entry.set("value", value)?;
            targets.set(index + 1, entry)?;
        }

        let ctx = self.lua.create_table()?;
        ctx.set("targets", targets)?;
        ctx.set("options", self.encode(&input.options)?)?;
        ctx.set("isatty", input.isatty)?;

        Ok(ctx)
    }

    fn steps_table(&self, steps: &[Step]) -> Result<Table> {
        let table = self.lua.create_table()?;
        for (index, step) in steps.iter().enumerate() {
            match step {
                Step::Key(key) => table.set(index + 1, key.clone())?,
                Step::Index(value) => table.set(index + 1, *value)?,
            }
        }

        Ok(table)
    }

    /// The `run` function of one registered interface or action.
    fn run_function(
        &self,
        registry_key: &str,
        label: &str,
        name: &str,
    ) -> Result<mlua::Function> {
        let registry = self.registry()?;
        let entries: Table = registry.get(registry_key)?;
        let entry: Table = entries.get(name).map_err(|_| {
            anyhow::anyhow!("{label} '{name}' is not declared in configuration.")
        })?;

        entry
            .get("run")
            .map_err(|_| anyhow::anyhow!("{label} '{name}' has no run function."))
    }

    /// Runs `logic.lua` against one Entity from its read bytecode chunks.
    ///
    /// Each read locator becomes one loaded chunk function. The Logic script
    /// calls that function for every covering read, so every hook run gets a
    /// fresh Lua value and never sees the Lock tree or the chunk itself. Hooks
    /// run with the canonical configuration directory as their execution
    /// working directory.
    pub fn evaluate_logic_chunks(
        &self,
        media_type: &str,
        read_chunks: &BTreeMap<String, BytecodeChunk>,
    ) -> Result<EvaluatedEntity> {
        self.clear_entity_env()?;
        let read_fns = self.lua.create_table()?;
        for (read, chunk) in read_chunks {
            let function = self
                .load_chunk(chunk.bytes())
                .with_context(|| format!("Failed to load the read chunk for '{read}'"))?;
            read_fns.set(read.as_str(), function)?;
        }

        self.with_config_dir(|| self.run_logic(media_type, read_fns))
    }

    fn load_chunk(&self, bytes: &[u8]) -> Result<mlua::Function> {
        self.lua
            .load(bytes)
            .set_name("lock_chunk")
            .into_function()
            .context("Failed to load a lock bytecode chunk")
    }

    fn run_logic(
        &self,
        media_type: &str,
        read_fns: mlua::Table,
    ) -> Result<EvaluatedEntity> {
        let eval_fn: mlua::Function =
            self.lua.globals().get("__DATAMILE_EVALUATE_LOGIC")?;
        let res: mlua::Table = eval_fn.call((media_type, read_fns))?;

        Ok(EvaluatedEntity {
            filters: true_names(&res, "filters")?,
            facets: facet_values(&res)?,
            orders: orders(&res)?,
        })
    }

    /// Runs each Facet `values` hook once over the observed facet values.
    ///
    /// Observed names arrive in natural string order. A hook error or an
    /// invalid result returns an error so the caller can keep the old state.
    /// Hooks run with the canonical configuration directory as their execution
    /// working directory.
    pub fn evaluate_facet_values(
        &self,
        observed: &HashMap<String, Vec<String>>,
    ) -> Result<HashMap<String, Vec<String>>> {
        self.clear_entity_env()?;
        let order_fn: mlua::Function =
            self.lua.globals().get("__DATAMILE_ORDER_FACETS")?;
        let argument = self.encode(observed)?;
        let value: mlua::Value = self.with_config_dir(|| {
            order_fn
                .call(argument)
                .context("Failed to order facet values")
        })?;

        self.decode(value)
            .context("Facet values hook returned an invalid map")
    }

    /// Runs Phase 1 discovery for one media root and returns the selected
    /// paths as text.
    pub(crate) fn select_media_roots(
        &self,
        media_type: &str,
        dir: &Path,
        working_dir: &Path,
    ) -> Result<Vec<String>> {
        let dir_text = dir
            .to_str()
            .ok_or_else(|| anyhow!("media root is not valid UTF-8: {}", dir.display()))?;
        let selected: mlua::Value = self.with_working_dir(working_dir, || {
            let select_fn: mlua::Function =
                self.lua.globals().get("__DATAMILE_MEDIA_SELECT")?;

            Ok(select_fn.call((media_type, dir_text))?)
        })?;

        self.decode(selected)
            .context("select must return a list of paths")
    }

    /// Sets the cache root the object readers use.
    pub(crate) fn set_cache_root(&self, cache_root: PathBuf) {
        crate::lua_state::installed_state_mut(&self.lua).set_cache_root(cache_root);
    }

    /// Adds `dir` to the Lua module search path.
    pub(crate) fn append_package_path(&self, dir: &Path) -> Result<()> {
        let package: Table = self.lua.globals().get("package")?;
        let current: String = package.get("path")?;
        let updated = format!("{current};{}/?.lua", dir.display());
        Ok(package.set("path", updated)?)
    }

    /// Runs one of the domain's own scripts, in the real globals.
    pub(crate) fn exec_chunk(&self, code: &str, name: &str) -> Result<()> {
        Ok(self.lua.load(code).set_name(name).exec()?)
    }

    /// Runs a chunk from the config itself, inside the isolated user
    /// environment.
    ///
    /// `init.lua` and every file it loads must run there: what the config
    /// writes is config state, and what a hook writes must not reach the next
    /// entity.
    pub(crate) fn exec_user_chunk(&self, code: &str, name: &str) -> Result<()> {
        Ok(datamile_stdlib::exec_in_env(&self.lua, code, name)?)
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
        datamile_stdlib::clear_memo(&self.lua);
    }

    /// Makes the globals `init.lua` wrote the baseline every hook overlays.
    ///
    /// A hook still reads them, but nothing it writes lands there.
    pub(crate) fn config_loaded(&self) -> Result<()> {
        Ok(datamile_stdlib::promote_env_baseline(&self.lua)?)
    }

    /// Drops every global the previous entity's hooks wrote.
    pub(crate) fn clear_entity_env(&self) -> Result<()> {
        Ok(datamile_stdlib::reset_env_overlay(&self.lua)?)
    }

    /// Starts a compile scope on this VM.
    pub(crate) fn compile_guard(&self) -> Result<CompileGuard> {
        self.lua
            .app_data_ref::<EngineState>()
            .map(|state| state.compile_guard())
            .context("EngineState is not initialized")
    }

    pub(crate) fn encode<T: serde::Serialize>(&self, value: &T) -> Result<mlua::Value> {
        Ok(self.lua.to_value_with(value, serialize_options())?)
    }

    pub(crate) fn decode<T: DeserializeOwned>(&self, value: mlua::Value) -> Result<T> {
        Ok(self.lua.from_value(value)?)
    }

    /// Runs one Lua statement chunk in the loaded configuration VM with the
    /// host `d.mpd` uses for this eval run.
    ///
    /// The chunk sees the promoted configuration baseline and the module path
    /// from the configuration load. Return values are discarded. `working_dir`
    /// is the execution working directory for the chunk; the CLI passes its
    /// canonical process directory.
    pub fn execute_eval(
        &self,
        code: &str,
        host: &Arc<dyn MpdHost>,
        working_dir: &Path,
    ) -> Result<()> {
        install_mpd_host(&self.lua, host)?;
        self.with_working_dir(working_dir, || self.exec_user_chunk(code, "eval"))
    }

    pub(crate) fn call_global<T: DeserializeOwned>(&self, fn_name: &str) -> Result<T> {
        let func: mlua::Function = self.lua.globals().get(fn_name)?;
        let value: mlua::Value = func.call(())?;

        self.decode(value)
    }

    fn registry(&self) -> Result<Table> {
        Ok(self.lua.globals().get("REGISTRY")?)
    }
}

/// The lock table one target names. `lock_index` is 1-based, so Lua reads it
/// without a conversion.
fn lock_table(lock_tables: &[Table], lock_index: usize) -> Result<&Table> {
    let index = lock_index
        .checked_sub(1)
        .context("action target lock index must be 1 or more")?;

    lock_tables
        .get(index)
        .with_context(|| format!("action target lock index {lock_index} is out of range"))
}

/// Walks `steps` inside one Entity value and returns the value or `nil`.
///
/// A step that does not land gives `nil`, the same as `d.get`, so
/// `value == d.get(lock[media], steps)` holds for every target.
fn walk_steps(mut current: mlua::Value, steps: &[Step]) -> Result<mlua::Value> {
    for step in steps {
        let mlua::Value::Table(table) = &current else {
            return Ok(mlua::Value::Nil);
        };

        current = match step {
            Step::Key(key) => table.get(key.as_str())?,
            Step::Index(index) => table.get(*index)?,
        };
    }

    Ok(current)
}

/// One logic section, when the Lua result carries it.
///
/// The logic script always writes all six sections, but a caller that swaps the
/// script must not lose an entity because a section is absent.
fn optional_table(res: &Table, field: &str) -> Result<Option<Table>> {
    match res.get::<mlua::Value>(field)? {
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
        let (name, value) = pair?;
        if matches!(value, mlua::Value::Boolean(true)) {
            names.insert(name);
        }
    }

    Ok(names)
}

/// The facet values every Facet returned.
///
/// The Lua hook already renders each value as text and wraps a scalar in a
/// list, so this reads one list of strings per Facet.
fn facet_values(res: &Table) -> Result<HashMap<String, Vec<String>>> {
    let Some(table) = optional_table(res, "facets")? else {
        return Ok(HashMap::new());
    };
    let mut facets = HashMap::new();

    for pair in table.pairs::<String, Table>() {
        let (name, list) = pair?;
        let mut values = Vec::new();
        for item in list.sequence_values::<String>() {
            values.push(item?);
        }
        facets.insert(name, values);
    }

    Ok(facets)
}

/// The Order keys the Lua result declared, keyed by unit name.
fn orders(res: &Table) -> Result<HashMap<String, SortKey>> {
    let Some(table) = optional_table(res, "orders")? else {
        return Ok(HashMap::new());
    };
    let mut extracted = HashMap::new();

    for pair in table.pairs::<String, mlua::Value>() {
        let (key, value) = pair?;
        let owner = format!("order '{key}'");
        let sort_key = crate::lua_sort::lua_order_to_sort_key(&value, &owner)?;
        extracted.insert(key, sort_key);
    }

    Ok(extracted)
}
