use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use datamile_mpd::{MpdCommand, MpdEngine, ReplayGainMode, SeekDirection, SingleMode};
use datamile_stdlib::serialize_options;
use mlua::{Lua, LuaSerdeExt, Table, Value, Variadic};

use crate::session::SessionObject;

/// The service error for a disabled MPD service.
pub const MPD_DISABLED_ERROR: &str = "MPD is disabled";
/// The service error when MPD can connect to no server.
pub const MPD_CONNECTION_DOWN_ERROR: &str = "MPD connection is down";

/// Whether the MPD service is enabled for one call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceState {
    Off,
    On,
}

const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

/// Validates and runs one `d.mpd` call against one MPD engine.
///
/// Validation runs when the command is built. The service and connection
/// checks run before path translation, then the engine executes the command on
/// its active run.
pub fn run_mpd_call(
    command: MpdCommand,
    service: ServiceState,
    engine: &MpdEngine,
    base: Option<&Path>,
) -> Result<(), String> {
    if service == ServiceState::Off {
        return Err(MPD_DISABLED_ERROR.to_string());
    }
    if engine.latest_sample().is_none() {
        return Err(MPD_CONNECTION_DOWN_ERROR.to_string());
    }
    let base = base.ok_or_else(|| "mpd.music_directory is not configured".to_string())?;
    let command = translate_command(command, base)?;

    engine.execute(command)
}

fn translate_command(command: MpdCommand, base: &Path) -> Result<MpdCommand, String> {
    match command {
        MpdCommand::Replace { paths, start } => Ok(MpdCommand::Replace {
            paths: translate_paths(&paths, base)?,
            start,
        }),
        MpdCommand::Add { paths, at } => Ok(MpdCommand::Add {
            paths: translate_paths(&paths, base)?,
            at,
        }),
        other => Ok(other),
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

/// The host seam for every `d.mpd` call in one Action or eval run.
pub trait MpdHost: Send + Sync {
    /// Reads the current tagged session object for `d.mpd.session()`.
    fn session(&self) -> Result<SessionObject, String>;
    /// Runs one `d.mpd` command and waits for its answer.
    fn call(&self, command: MpdCommand) -> Result<(), String>;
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

    fn call(&self, _command: MpdCommand) -> Result<(), String> {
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
    F: Fn(&Variadic<Value>) -> mlua::Result<MpdCommand> + 'static,
{
    let host = Arc::clone(host);
    let function = lua.create_function(move |_lua, args: Variadic<Value>| {
        let command = parse(&args)?;
        host.call(command)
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
        Ok(MpdCommand::Replace { paths, start })
    })?;
    add_command(lua, table, "add", host, |args| {
        let paths = expect_paths(args.first(), "d.mpd.add", "paths")?;
        let at = expect_position_option(args.get(1), "d.mpd.add", "options", "at")?;
        Ok(MpdCommand::Add { paths, at })
    })?;
    add_command(lua, table, "remove", host, |args| {
        let id = expect_integer(args.first(), "d.mpd.remove", "id", MAX_SAFE_INTEGER)?;
        Ok(MpdCommand::Remove { id })
    })?;
    add_command(lua, table, "move", host, |args| {
        let id = expect_integer(args.first(), "d.mpd.move", "id", MAX_SAFE_INTEGER)?;
        let position = expect_index(args.get(1), "d.mpd.move", "position")?;
        Ok(MpdCommand::Move { id, position })
    })?;
    add_command(lua, table, "clear", host, |_args| Ok(MpdCommand::Clear))?;
    add_command(lua, table, "shuffle", host, |_args| Ok(MpdCommand::Shuffle))
}

fn add_player_commands(
    lua: &Lua,
    table: &Table,
    host: &Arc<dyn MpdHost>,
) -> mlua::Result<()> {
    add_command(lua, table, "play", host, |_args| Ok(MpdCommand::Play))?;
    add_command(lua, table, "jump", host, |args| {
        let id = expect_integer(args.first(), "d.mpd.jump", "id", MAX_SAFE_INTEGER)?;
        Ok(MpdCommand::Jump { id })
    })?;
    add_command(lua, table, "pause", host, |_args| Ok(MpdCommand::Pause))?;
    add_command(lua, table, "resume", host, |_args| Ok(MpdCommand::Resume))?;
    add_command(lua, table, "stop", host, |_args| Ok(MpdCommand::Stop))?;
    add_command(lua, table, "next", host, |_args| Ok(MpdCommand::Next))?;
    add_command(lua, table, "previous", host, |_args| {
        Ok(MpdCommand::Previous)
    })?;
    add_command(lua, table, "seek", host, |args| {
        let absolute = expect_duration(args.first(), "d.mpd.seek", "seconds")?;
        Ok(MpdCommand::Seek { absolute })
    })?;
    add_command(lua, table, "seek_by", host, |args| {
        let seconds = expect_finite_number(args.first(), "d.mpd.seek_by", "seconds")?;
        let (direction, amount) = signed_duration(seconds, "d.mpd.seek_by", "seconds")?;
        Ok(MpdCommand::SeekBy { direction, amount })
    })?;
    add_command(lua, table, "seek_id", host, |args| {
        let id = expect_integer(args.first(), "d.mpd.seek_id", "id", MAX_SAFE_INTEGER)?;
        let absolute = expect_duration(args.get(1), "d.mpd.seek_id", "seconds")?;
        Ok(MpdCommand::SeekId { id, absolute })
    })
}

fn add_settings_commands(
    lua: &Lua,
    table: &Table,
    host: &Arc<dyn MpdHost>,
) -> mlua::Result<()> {
    add_command(lua, table, "set_volume", host, |args| {
        let percent = expect_integer(args.first(), "d.mpd.set_volume", "percent", 100)?;
        Ok(MpdCommand::SetVolume {
            percent: percent as u8,
        })
    })?;
    add_command(lua, table, "set_repeat", host, |args| {
        let on = expect_bool(args.first(), "d.mpd.set_repeat", "on")?;
        Ok(MpdCommand::SetRepeat { on })
    })?;
    add_command(lua, table, "set_random", host, |args| {
        let on = expect_bool(args.first(), "d.mpd.set_random", "on")?;
        Ok(MpdCommand::SetRandom { on })
    })?;
    add_command(lua, table, "set_single", host, |args| {
        let mode = expect_single_mode(args.first(), "d.mpd.set_single")?;
        Ok(MpdCommand::SetSingle { mode })
    })?;
    add_command(lua, table, "set_consume", host, |args| {
        let on = expect_bool(args.first(), "d.mpd.set_consume", "on")?;
        Ok(MpdCommand::SetConsume { on })
    })?;
    add_command(lua, table, "set_crossfade", host, |args| {
        let duration = expect_duration(args.first(), "d.mpd.set_crossfade", "seconds")?;
        Ok(MpdCommand::SetCrossfade { duration })
    })?;
    add_command(lua, table, "set_replay_gain", host, |args| {
        let mode = expect_replay_gain_mode(args.first(), "d.mpd.set_replay_gain")?;
        Ok(MpdCommand::SetReplayGain { mode })
    })
}

fn expect_single_mode(value: Option<&Value>, function: &str) -> mlua::Result<SingleMode> {
    let mode =
        expect_choice(value, function, "mode", &["disabled", "enabled", "oneshot"])?;

    match mode.as_str() {
        "disabled" => Ok(SingleMode::Disabled),
        "enabled" => Ok(SingleMode::Enabled),
        "oneshot" => Ok(SingleMode::Oneshot),
        _ => Err(arg_error(
            function,
            "mode",
            "one of disabled, enabled, oneshot",
        )),
    }
}

fn expect_replay_gain_mode(
    value: Option<&Value>,
    function: &str,
) -> mlua::Result<ReplayGainMode> {
    let mode =
        expect_choice(value, function, "mode", &["off", "track", "album", "auto"])?;

    match mode.as_str() {
        "off" => Ok(ReplayGainMode::Off),
        "track" => Ok(ReplayGainMode::Track),
        "album" => Ok(ReplayGainMode::Album),
        "auto" => Ok(ReplayGainMode::Auto),
        _ => Err(arg_error(
            function,
            "mode",
            "one of off, track, album, auto",
        )),
    }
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

fn expect_duration(
    value: Option<&Value>,
    function: &str,
    argument: &str,
) -> mlua::Result<Duration> {
    let number = expect_finite_number(value, function, argument)?;
    if number < 0.0 {
        return Err(arg_error(function, argument, "a non-negative number"));
    }
    Duration::try_from_secs_f64(number)
        .map_err(|_| arg_error(function, argument, "a finite non-negative number"))
}

fn signed_duration(
    seconds: f64,
    function: &str,
    argument: &str,
) -> mlua::Result<(SeekDirection, Duration)> {
    if !seconds.is_finite() {
        return Err(arg_error(function, argument, "a finite number"));
    }
    let direction = if seconds >= 0.0 {
        SeekDirection::Forward
    } else {
        SeekDirection::Backward
    };
    let amount = Duration::try_from_secs_f64(seconds.abs())
        .map_err(|_| arg_error(function, argument, "a finite number"))?;

    Ok((direction, amount))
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
