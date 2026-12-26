use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use datamile_mpd::{
    MpdCommand, MpdEngine, ReplayGainMode, SeekDirection, SingleMode as MpdSingleMode,
};
use datamile_stdlib::serialize_options;
use mlua::{Lua, LuaSerdeExt, Table, Value, Variadic};

use crate::session::SessionObject;

/// The service error for a disabled MPD service.
pub const MPD_DISABLED_ERROR: &str = "MPD is disabled";
/// The service error when MPD can connect to no server.
pub const MPD_CONNECTION_DOWN_ERROR: &str = "MPD connection is down";

/// The method name every `mpd_command` request carries on the wire.
pub const MPD_COMMAND_METHOD: &str = "mpd_command";

/// Whether the MPD service is enabled for one call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceState {
    Off,
    On,
}

/// A boolean setting exposed as a named choice instead of a raw bool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Switch {
    Off,
    On,
}

impl From<bool> for Switch {
    fn from(value: bool) -> Self {
        if value { Self::On } else { Self::Off }
    }
}

impl From<Switch> for bool {
    fn from(value: Switch) -> Self {
        matches!(value, Switch::On)
    }
}

impl serde::Serialize for Switch {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bool((*self).into())
    }
}

impl<'de> serde::Deserialize<'de> for Switch {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        let value = <bool as serde::Deserialize>::deserialize(deserializer)?;
        Ok(Self::from(value))
    }
}

const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

/// One `d.mpd` call as the control wire and the host seam carry it.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MpdCall {
    #[serde(default = "mpd_command_method")]
    pub(crate) method: String,
    pub(crate) function: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) paths: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) start: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) at: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) position: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) seconds: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) percent: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) on: Option<Switch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) mode: Option<String>,
}

fn mpd_command_method() -> String {
    MPD_COMMAND_METHOD.to_string()
}

impl MpdCall {
    fn empty(function: &str) -> Self {
        Self {
            method: mpd_command_method(),
            function: function.to_string(),
            paths: None,
            start: None,
            at: None,
            id: None,
            position: None,
            seconds: None,
            percent: None,
            on: None,
            mode: None,
        }
    }

    #[must_use]
    pub(crate) fn replace(paths: Vec<String>, start: usize) -> Self {
        Self {
            paths: Some(paths),
            start: Some(start),
            ..Self::empty("replace")
        }
    }

    #[must_use]
    pub(crate) fn add(paths: Vec<String>, at: Option<usize>) -> Self {
        Self {
            paths: Some(paths),
            at,
            ..Self::empty("add")
        }
    }

    #[must_use]
    pub(crate) fn remove(id: u64) -> Self {
        Self {
            id: Some(id),
            ..Self::empty("remove")
        }
    }

    #[must_use]
    pub(crate) fn move_item(id: u64, position: usize) -> Self {
        Self {
            id: Some(id),
            position: Some(position),
            ..Self::empty("move")
        }
    }

    #[must_use]
    pub(crate) fn clear() -> Self {
        Self::empty("clear")
    }

    #[must_use]
    pub(crate) fn shuffle() -> Self {
        Self::empty("shuffle")
    }

    #[must_use]
    pub(crate) fn play() -> Self {
        Self::empty("play")
    }

    #[must_use]
    pub(crate) fn jump(id: u64) -> Self {
        Self {
            id: Some(id),
            ..Self::empty("jump")
        }
    }

    #[must_use]
    pub(crate) fn pause() -> Self {
        Self::empty("pause")
    }

    #[must_use]
    pub(crate) fn resume() -> Self {
        Self::empty("resume")
    }

    #[must_use]
    pub(crate) fn stop() -> Self {
        Self::empty("stop")
    }

    #[must_use]
    pub(crate) fn next() -> Self {
        Self::empty("next")
    }

    #[must_use]
    pub(crate) fn previous() -> Self {
        Self::empty("previous")
    }

    #[must_use]
    pub(crate) fn seek(seconds: f64) -> Self {
        Self {
            seconds: Some(seconds),
            ..Self::empty("seek")
        }
    }

    #[must_use]
    pub(crate) fn seek_by(seconds: f64) -> Self {
        Self {
            seconds: Some(seconds),
            ..Self::empty("seek_by")
        }
    }

    #[must_use]
    pub(crate) fn seek_id(id: u64, seconds: f64) -> Self {
        Self {
            id: Some(id),
            seconds: Some(seconds),
            ..Self::empty("seek_id")
        }
    }

    #[must_use]
    pub(crate) fn set_volume(percent: u8) -> Self {
        Self {
            percent: Some(percent),
            ..Self::empty("set_volume")
        }
    }

    #[must_use]
    pub(crate) fn set_repeat(on: Switch) -> Self {
        Self {
            on: Some(on),
            ..Self::empty("set_repeat")
        }
    }

    #[must_use]
    pub(crate) fn set_random(on: Switch) -> Self {
        Self {
            on: Some(on),
            ..Self::empty("set_random")
        }
    }

    #[must_use]
    pub(crate) fn set_consume(on: Switch) -> Self {
        Self {
            on: Some(on),
            ..Self::empty("set_consume")
        }
    }

    #[must_use]
    pub(crate) fn set_single(mode: &str) -> Self {
        Self {
            mode: Some(mode.to_string()),
            ..Self::empty("set_single")
        }
    }

    #[must_use]
    pub(crate) fn set_crossfade(seconds: f64) -> Self {
        Self {
            seconds: Some(seconds),
            ..Self::empty("set_crossfade")
        }
    }

    #[must_use]
    pub(crate) fn set_replay_gain(mode: &str) -> Self {
        Self {
            mode: Some(mode.to_string()),
            ..Self::empty("set_replay_gain")
        }
    }

    fn operation(&self) -> Result<MpdOperation, String> {
        if self.method != MPD_COMMAND_METHOD {
            return Err(format!(
                "method: expected '{MPD_COMMAND_METHOD}', got '{}'",
                self.method
            ));
        }

        match self.function.as_str() {
            "replace" => self.replace_operation(),
            "add" => self.add_operation(),
            "remove" => self.remove_operation(),
            "move" => self.move_operation(),
            "clear" => self.no_fields("clear", MpdCommand::Clear),
            "shuffle" => self.no_fields("shuffle", MpdCommand::Shuffle),
            "play" => self.no_fields("play", MpdCommand::Play),
            "jump" => self.jump_operation(),
            "pause" => self.no_fields("pause", MpdCommand::Pause),
            "resume" => self.no_fields("resume", MpdCommand::Resume),
            "stop" => self.no_fields("stop", MpdCommand::Stop),
            "next" => self.no_fields("next", MpdCommand::Next),
            "previous" => self.no_fields("previous", MpdCommand::Previous),
            "seek" => self.seek_operation(),
            "seek_by" => self.seek_by_operation(),
            "seek_id" => self.seek_id_operation(),
            "set_volume" => self.set_volume_operation(),
            "set_repeat" => self.switch_command("set_repeat", "on", |on| {
                MpdCommand::SetRepeat { on: on.into() }
            }),
            "set_random" => self.switch_command("set_random", "on", |on| {
                MpdCommand::SetRandom { on: on.into() }
            }),
            "set_consume" => self.switch_command("set_consume", "on", |on| {
                MpdCommand::SetConsume { on: on.into() }
            }),
            "set_single" => self.set_single_operation(),
            "set_crossfade" => self.set_crossfade_operation(),
            "set_replay_gain" => self.set_replay_gain_operation(),
            _ => Err(format!("function: unknown function '{}'", self.function)),
        }
    }

    fn replace_operation(&self) -> Result<MpdOperation, String> {
        self.reject_unexpected("replace", &["paths", "start"])?;
        let paths = required(self.paths.clone(), "paths", "replace")?;
        let start = required_index(self.start, "start", "replace")?;
        Ok(MpdOperation::Replace { paths, start })
    }

    fn add_operation(&self) -> Result<MpdOperation, String> {
        self.reject_unexpected("add", &["paths", "at"])?;
        let paths = required(self.paths.clone(), "paths", "add")?;
        let at = match self.at {
            Some(at) => Some(checked_index(at, "at")?),
            None => None,
        };
        Ok(MpdOperation::Add { paths, at })
    }

    fn remove_operation(&self) -> Result<MpdOperation, String> {
        self.reject_unexpected("remove", &[])?;
        let id = required_id(self.id, "id", "remove")?;
        Ok(MpdOperation::Direct(MpdCommand::Remove { id }))
    }

    fn move_operation(&self) -> Result<MpdOperation, String> {
        self.reject_unexpected("move", &["id", "position"])?;
        let id = required_id(self.id, "id", "move")?;
        let position = required_index(self.position, "position", "move")?;
        Ok(MpdOperation::Direct(MpdCommand::Move { id, position }))
    }

    fn jump_operation(&self) -> Result<MpdOperation, String> {
        self.reject_unexpected("jump", &["id"])?;
        let id = required_id(self.id, "id", "jump")?;
        Ok(MpdOperation::Direct(MpdCommand::Jump { id }))
    }

    fn seek_operation(&self) -> Result<MpdOperation, String> {
        self.reject_unexpected("seek", &["seconds"])?;
        let absolute = required_seconds(self.seconds, "seconds", "seek")?;
        Ok(MpdOperation::Direct(MpdCommand::Seek { absolute }))
    }

    fn seek_by_operation(&self) -> Result<MpdOperation, String> {
        self.reject_unexpected("seek_by", &["seconds"])?;
        let value = required(self.seconds, "seconds", "seek_by")?;
        let (direction, amount) = signed_seconds(value)?;
        Ok(MpdOperation::Direct(MpdCommand::SeekBy {
            direction,
            amount,
        }))
    }

    fn seek_id_operation(&self) -> Result<MpdOperation, String> {
        self.reject_unexpected("seek_id", &["id", "seconds"])?;
        let id = required_id(self.id, "id", "seek_id")?;
        let absolute = required_seconds(self.seconds, "seconds", "seek_id")?;
        Ok(MpdOperation::Direct(MpdCommand::SeekId { id, absolute }))
    }

    fn set_volume_operation(&self) -> Result<MpdOperation, String> {
        self.reject_unexpected("set_volume", &["percent"])?;
        let percent = required(self.percent, "percent", "set_volume")?;
        if percent > 100 {
            return Err(format!("percent: value {percent} is outside 0..=100"));
        }
        Ok(MpdOperation::Direct(MpdCommand::SetVolume { percent }))
    }

    fn set_single_operation(&self) -> Result<MpdOperation, String> {
        self.reject_unexpected("set_single", &["mode"])?;
        let mode = required(self.mode.clone(), "mode", "set_single")?;
        let mode = match mode.as_str() {
            "disabled" => MpdSingleMode::Disabled,
            "enabled" => MpdSingleMode::Enabled,
            "oneshot" => MpdSingleMode::Oneshot,
            _ => {
                return Err(format!(
                    "mode: expected disabled, enabled, or oneshot, got '{mode}'"
                ));
            }
        };
        Ok(MpdOperation::Direct(MpdCommand::SetSingle { mode }))
    }

    fn set_crossfade_operation(&self) -> Result<MpdOperation, String> {
        self.reject_unexpected("set_crossfade", &["seconds"])?;
        let duration = required_seconds(self.seconds, "seconds", "set_crossfade")?;
        Ok(MpdOperation::Direct(MpdCommand::SetCrossfade { duration }))
    }

    fn set_replay_gain_operation(&self) -> Result<MpdOperation, String> {
        self.reject_unexpected("set_replay_gain", &["mode"])?;
        let mode = required(self.mode.clone(), "mode", "set_replay_gain")?;
        let mode = match mode.as_str() {
            "off" => ReplayGainMode::Off,
            "track" => ReplayGainMode::Track,
            "album" => ReplayGainMode::Album,
            "auto" => ReplayGainMode::Auto,
            _ => {
                return Err(format!(
                    "mode: expected off, track, album, or auto, got '{mode}'"
                ));
            }
        };
        Ok(MpdOperation::Direct(MpdCommand::SetReplayGain { mode }))
    }

    fn no_fields(
        &self,
        function: &str,
        command: MpdCommand,
    ) -> Result<MpdOperation, String> {
        self.reject_unexpected(function, &[])?;

        Ok(MpdOperation::Direct(command))
    }

    fn switch_command(
        &self,
        function: &str,
        field: &str,
        build: impl FnOnce(Switch) -> MpdCommand,
    ) -> Result<MpdOperation, String> {
        self.reject_unexpected(function, &[field])?;
        let value = required(self.on, field, function)?;

        Ok(MpdOperation::Direct(build(value)))
    }

    fn reject_unexpected(&self, function: &str, allowed: &[&str]) -> Result<(), String> {
        let fields = [
            ("paths", self.paths.is_some()),
            ("start", self.start.is_some()),
            ("at", self.at.is_some()),
            ("id", self.id.is_some()),
            ("position", self.position.is_some()),
            ("seconds", self.seconds.is_some()),
            ("percent", self.percent.is_some()),
            ("on", self.on.is_some()),
            ("mode", self.mode.is_some()),
        ];

        for (name, present) in fields {
            if present && !allowed.contains(&name) {
                return Err(format!(
                    "{name}: field is not valid for function '{function}'"
                ));
            }
        }

        Ok(())
    }
}

fn required<T>(value: Option<T>, field: &str, function: &str) -> Result<T, String> {
    value.ok_or_else(|| format!("{field}: field is required for function '{function}'"))
}

fn checked_index(value: usize, field: &str) -> Result<usize, String> {
    if u64::try_from(value).is_ok_and(|value| value <= MAX_SAFE_INTEGER) {
        return Ok(value);
    }

    Err(format!("{field}: value is outside 0..={MAX_SAFE_INTEGER}"))
}

fn required_index(
    value: Option<usize>,
    field: &str,
    function: &str,
) -> Result<usize, String> {
    let value = required(value, field, function)?;

    checked_index(value, field)
}

fn required_id(value: Option<u64>, field: &str, function: &str) -> Result<u64, String> {
    let value = required(value, field, function)?;
    if value > MAX_SAFE_INTEGER {
        return Err(format!("{field}: value is outside 0..={MAX_SAFE_INTEGER}"));
    }

    Ok(value)
}

fn required_seconds(
    value: Option<f64>,
    field: &str,
    function: &str,
) -> Result<Duration, String> {
    let value = required(value, field, function)?;
    if !value.is_finite() || value < 0.0 {
        return Err(format!("{field}: expected a finite non-negative number"));
    }

    Duration::try_from_secs_f64(value)
        .map_err(|_| format!("{field}: expected a finite non-negative number"))
}

fn signed_seconds(value: f64) -> Result<(SeekDirection, Duration), String> {
    if !value.is_finite() {
        return Err("seconds: expected a finite number".to_string());
    }
    let direction = if value >= 0.0 {
        SeekDirection::Forward
    } else {
        SeekDirection::Backward
    };
    let amount = Duration::try_from_secs_f64(value.abs())
        .map_err(|_| "seconds: expected a finite number".to_string())?;

    Ok((direction, amount))
}

enum MpdOperation {
    Replace {
        paths: Vec<String>,
        start: usize,
    },
    Add {
        paths: Vec<String>,
        at: Option<usize>,
    },
    Direct(MpdCommand),
}

impl MpdOperation {
    fn into_command(self, base: &Path) -> Result<MpdCommand, String> {
        match self {
            Self::Replace { paths, start } => Ok(MpdCommand::Replace {
                uris: translate_paths(&paths, base)?,
                start,
            }),
            Self::Add { paths, at } => Ok(MpdCommand::Add {
                uris: translate_paths(&paths, base)?,
                at,
            }),
            Self::Direct(command) => Ok(command),
        }
    }
}

fn translate_paths(paths: &[String], base: &Path) -> Result<Vec<String>, String> {
    paths
        .iter()
        .map(|path| translate_path(path, base))
        .collect()
}

fn translate_path(path: &str, base: &Path) -> Result<String, String> {
    let target = Path::new(path);
    if !target.is_absolute() {
        return Err(format!("path '{path}' is not absolute"));
    }

    let normalized = lexical_normalize(target);
    let relative = normalized
        .strip_prefix(base)
        .map_err(|_| outside_error(path, base))?;
    let text = relative
        .to_str()
        .ok_or_else(|| format!("path '{path}' is not UTF-8"))?;

    Ok(text.replace('\\', "/"))
}

fn lexical_normalize(path: &Path) -> std::path::PathBuf {
    use std::path::Component;

    let mut normalized = std::path::PathBuf::new();
    for component in path.components() {
        match component {
            Component::RootDir | Component::Prefix(_) => {
                normalized.push(component.as_os_str());
            }
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            Component::Normal(part) => normalized.push(part),
        }
    }
    normalized
}

fn outside_error(path: &str, base: &Path) -> String {
    format!(
        "path '{path}' is outside mpd.music_directory '{}'",
        base.display()
    )
}

/// Validates and runs one `d.mpd` call against one MPD engine.
///
/// Validation runs before the service check, then the connection state, then
/// path translation. The engine executes the command on its active run.
pub fn run_mpd_call(
    call: &MpdCall,
    service: ServiceState,
    engine: &MpdEngine,
    base: Option<&Path>,
) -> Result<(), String> {
    let operation = call.operation()?;
    if service == ServiceState::Off {
        return Err(MPD_DISABLED_ERROR.to_string());
    }
    if engine.latest_sample().is_none() {
        return Err(MPD_CONNECTION_DOWN_ERROR.to_string());
    }
    let base = base.ok_or_else(|| "mpd.music_directory is not configured".to_string())?;
    let command = operation.into_command(base)?;

    engine.execute(command)
}

/// The host seam for every `d.mpd` call in one Action or eval run.
pub trait MpdHost: Send + Sync {
    /// Reads the current tagged session object for `d.mpd.session()`.
    fn session(&self) -> Result<SessionObject, String>;
    /// Runs one `d.mpd` command and waits for its answer.
    fn call(&self, call: MpdCall) -> Result<(), String>;
}

/// The host a VM uses when no MPD service exists.
struct DisabledMpdHost;

/// A disabled host for a run with no MPD service.
pub(crate) fn disabled_host() -> Arc<dyn MpdHost> {
    Arc::new(DisabledMpdHost)
}

impl MpdHost for DisabledMpdHost {
    fn session(&self) -> Result<SessionObject, String> {
        Ok(SessionObject::Disabled)
    }

    fn call(&self, _call: MpdCall) -> Result<(), String> {
        Err(MPD_DISABLED_ERROR.to_string())
    }
}

/// Installs one host as `d.mpd` for the next Action or eval run.
pub(crate) fn install_mpd_host(lua: &Lua, host: &Arc<dyn MpdHost>) -> mlua::Result<()> {
    let table = build_mpd_table(lua, host)?;
    let datamile: Table = lua.globals().get("datamile")?;
    datamile.set("mpd", table)
}

/// Removes the `d.mpd` table after one Action run.
pub(crate) fn clear_mpd_host(lua: &Lua) -> mlua::Result<()> {
    let datamile: Table = lua.globals().get("datamile")?;
    datamile.set("mpd", Value::Nil)
}

fn build_mpd_table(lua: &Lua, host: &Arc<dyn MpdHost>) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let session_host = Arc::clone(host);
    table.set(
        "session",
        lua.create_function(move |lua, _args: Variadic<Value>| {
            session_value(lua, &*session_host)
        })?,
    )?;
    add_queue_commands(lua, &table, host)?;
    add_player_commands(lua, &table, host)?;
    add_settings_commands(lua, &table, host)?;
    Ok(table)
}

fn session_value(lua: &Lua, host: &dyn MpdHost) -> mlua::Result<Value> {
    let session = host
        .session()
        .map_err(|error| mlua::Error::runtime(format!("d.mpd.session: {error}")))?;
    lua.to_value_with(&session, serialize_options())
        .map_err(mlua::Error::external)
}

fn add_command<F>(
    lua: &Lua,
    table: &Table,
    name: &'static str,
    host: &Arc<dyn MpdHost>,
    parse: F,
) -> mlua::Result<()>
where
    F: Fn(&Variadic<Value>) -> mlua::Result<MpdCall> + 'static,
{
    let host = Arc::clone(host);
    let function = lua.create_function(move |_lua, args: Variadic<Value>| {
        let call = parse(&args)?;
        host.call(call)
            .map_err(|error| mlua::Error::runtime(format!("d.mpd.{name}: {error}")))
    })?;
    table.set(name, function)
}

fn add_queue_commands(
    lua: &Lua,
    table: &Table,
    host: &Arc<dyn MpdHost>,
) -> mlua::Result<()> {
    add_command(lua, table, "replace", host, |args| {
        let paths = expect_paths(args.first(), "d.mpd.replace", "paths")?;
        let start =
            expect_position_option(args.get(1), "d.mpd.replace", "options", "start")?
                .unwrap_or(0);
        Ok(MpdCall::replace(paths, start))
    })?;
    add_command(lua, table, "add", host, |args| {
        let paths = expect_paths(args.first(), "d.mpd.add", "paths")?;
        let at = expect_position_option(args.get(1), "d.mpd.add", "options", "at")?;
        Ok(MpdCall::add(paths, at))
    })?;
    add_command(lua, table, "remove", host, |args| {
        let id = expect_integer(args.first(), "d.mpd.remove", "id", MAX_SAFE_INTEGER)?;
        Ok(MpdCall::remove(id))
    })?;
    add_command(lua, table, "move", host, |args| {
        let id = expect_integer(args.first(), "d.mpd.move", "id", MAX_SAFE_INTEGER)?;
        let position = expect_index(args.get(1), "d.mpd.move", "position")?;
        Ok(MpdCall::move_item(id, position))
    })?;
    add_command(lua, table, "clear", host, |_args| Ok(MpdCall::clear()))?;
    add_command(lua, table, "shuffle", host, |_args| Ok(MpdCall::shuffle()))
}

fn add_player_commands(
    lua: &Lua,
    table: &Table,
    host: &Arc<dyn MpdHost>,
) -> mlua::Result<()> {
    add_command(lua, table, "play", host, |_args| Ok(MpdCall::play()))?;
    add_command(lua, table, "jump", host, |args| {
        let id = expect_integer(args.first(), "d.mpd.jump", "id", MAX_SAFE_INTEGER)?;
        Ok(MpdCall::jump(id))
    })?;
    add_command(lua, table, "pause", host, |_args| Ok(MpdCall::pause()))?;
    add_command(lua, table, "resume", host, |_args| Ok(MpdCall::resume()))?;
    add_command(lua, table, "stop", host, |_args| Ok(MpdCall::stop()))?;
    add_command(lua, table, "next", host, |_args| Ok(MpdCall::next()))?;
    add_command(
        lua,
        table,
        "previous",
        host,
        |_args| Ok(MpdCall::previous()),
    )?;
    add_command(lua, table, "seek", host, |args| {
        let seconds = expect_seconds_number(args.first(), "d.mpd.seek", "seconds")?;
        Ok(MpdCall::seek(seconds))
    })?;
    add_command(lua, table, "seek_by", host, |args| {
        let seconds = expect_finite_number(args.first(), "d.mpd.seek_by", "seconds")?;
        Ok(MpdCall::seek_by(seconds))
    })?;
    add_command(lua, table, "seek_id", host, |args| {
        let id = expect_integer(args.first(), "d.mpd.seek_id", "id", MAX_SAFE_INTEGER)?;
        let seconds = expect_seconds_number(args.get(1), "d.mpd.seek_id", "seconds")?;
        Ok(MpdCall::seek_id(id, seconds))
    })
}

fn add_settings_commands(
    lua: &Lua,
    table: &Table,
    host: &Arc<dyn MpdHost>,
) -> mlua::Result<()> {
    add_command(lua, table, "set_volume", host, |args| {
        let percent = expect_integer(args.first(), "d.mpd.set_volume", "percent", 100)?;
        Ok(MpdCall::set_volume(percent as u8))
    })?;
    add_command(lua, table, "set_repeat", host, |args| {
        let on = expect_bool(args.first(), "d.mpd.set_repeat", "on")?;
        Ok(MpdCall::set_repeat(Switch::from(on)))
    })?;
    add_command(lua, table, "set_random", host, |args| {
        let on = expect_bool(args.first(), "d.mpd.set_random", "on")?;
        Ok(MpdCall::set_random(Switch::from(on)))
    })?;
    add_command(lua, table, "set_single", host, |args| {
        let mode = expect_choice(
            args.first(),
            "d.mpd.set_single",
            "mode",
            &["disabled", "enabled", "oneshot"],
        )?;
        Ok(MpdCall::set_single(&mode))
    })?;
    add_command(lua, table, "set_consume", host, |args| {
        let on = expect_bool(args.first(), "d.mpd.set_consume", "on")?;
        Ok(MpdCall::set_consume(Switch::from(on)))
    })?;
    add_command(lua, table, "set_crossfade", host, |args| {
        let seconds =
            expect_seconds_number(args.first(), "d.mpd.set_crossfade", "seconds")?;
        Ok(MpdCall::set_crossfade(seconds))
    })?;
    add_command(lua, table, "set_replay_gain", host, |args| {
        let mode = expect_choice(
            args.first(),
            "d.mpd.set_replay_gain",
            "mode",
            &["off", "track", "album", "auto"],
        )?;
        Ok(MpdCall::set_replay_gain(&mode))
    })
}

fn arg_error(function: &str, argument: &str, expected: &str) -> mlua::Error {
    mlua::Error::runtime(format!("{function}: '{argument}' must be {expected}"))
}

fn expect_integer(
    value: Option<&Value>,
    function: &str,
    argument: &str,
    max: u64,
) -> mlua::Result<u64> {
    let value = value.cloned().unwrap_or(Value::Nil);
    let number = match value {
        Value::Integer(integer) => {
            if integer < 0 {
                return Err(arg_error(function, argument, "a non-negative whole number"));
            }
            integer as u64
        }
        Value::Number(number)
            if number.is_finite() && number >= 0.0 && number.fract() == 0.0 =>
        {
            if number > max as f64 {
                return Err(arg_error(function, argument, "a whole number in range"));
            }
            number as u64
        }
        _ => return Err(arg_error(function, argument, "a whole number")),
    };

    if number > max {
        return Err(arg_error(function, argument, "a whole number in range"));
    }
    Ok(number)
}

fn expect_index(
    value: Option<&Value>,
    function: &str,
    argument: &str,
) -> mlua::Result<usize> {
    let number = expect_integer(value, function, argument, MAX_SAFE_INTEGER)?;
    usize::try_from(number)
        .map_err(|_| arg_error(function, argument, "a whole number in range"))
}

fn expect_finite_number(
    value: Option<&Value>,
    function: &str,
    argument: &str,
) -> mlua::Result<f64> {
    match value.cloned().unwrap_or(Value::Nil) {
        Value::Integer(integer) => Ok(integer as f64),
        Value::Number(number) if number.is_finite() => Ok(number),
        _ => Err(arg_error(function, argument, "a finite number")),
    }
}

fn expect_seconds_number(
    value: Option<&Value>,
    function: &str,
    argument: &str,
) -> mlua::Result<f64> {
    let number = expect_finite_number(value, function, argument)?;
    if number < 0.0 {
        return Err(arg_error(function, argument, "a non-negative number"));
    }
    Duration::try_from_secs_f64(number)
        .map_err(|_| arg_error(function, argument, "a finite non-negative number"))?;

    Ok(number)
}

fn expect_bool(
    value: Option<&Value>,
    function: &str,
    argument: &str,
) -> mlua::Result<bool> {
    match value.cloned().unwrap_or(Value::Nil) {
        Value::Boolean(value) => Ok(value),
        _ => Err(arg_error(function, argument, "a boolean")),
    }
}

fn expect_choice(
    value: Option<&Value>,
    function: &str,
    argument: &str,
    allowed: &[&str],
) -> mlua::Result<String> {
    let Some(Value::String(text)) = value.cloned() else {
        return Err(arg_error(function, argument, "a string"));
    };
    let text = text
        .to_str()
        .map_err(|_| arg_error(function, argument, "a UTF-8 string"))?
        .to_string();
    if !allowed.contains(&text.as_str()) {
        let expected = allowed.join(", ");
        return Err(arg_error(function, argument, &format!("one of {expected}")));
    }

    Ok(text)
}

fn expect_paths(
    value: Option<&Value>,
    function: &str,
    argument: &str,
) -> mlua::Result<Vec<String>> {
    let Some(Value::Table(table)) = value.cloned() else {
        return Err(arg_error(function, argument, "a list of strings"));
    };
    let len = table.raw_len();
    let mut paths = Vec::with_capacity(len);

    for index in 1..=len {
        let item: Value = table
            .raw_get(index)
            .map_err(|_| arg_error(function, argument, "a list of strings"))?;
        let Value::String(text) = item else {
            return Err(arg_error(function, argument, "a list of strings"));
        };
        let text = text
            .to_str()
            .map_err(|_| arg_error(function, argument, "a list of UTF-8 strings"))?;
        paths.push(text.to_string());
    }

    Ok(paths)
}

fn expect_position_option(
    value: Option<&Value>,
    function: &str,
    argument: &str,
    key: &str,
) -> mlua::Result<Option<usize>> {
    let Some(value) = value else {
        return Ok(None);
    };
    match value {
        Value::Nil => Ok(None),
        Value::Table(table) => {
            let entry: Value = table.raw_get(key).map_err(|_| {
                arg_error(function, argument, "a table with a position field")
            })?;
            if entry.is_nil() {
                return Ok(None);
            }
            expect_index(Some(&entry), function, key).map(Some)
        }
        _ => Err(arg_error(function, argument, "a table")),
    }
}
