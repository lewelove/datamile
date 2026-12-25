use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use datamile_mpd::{MpdCommand, MpdConfig, ReplayGainMode, SeekDirection, SingleMode};
use datamile_stdlib::serialize_options;
use mlua::{Lua, LuaSerdeExt, Table, Value, Variadic};

use crate::session::SessionObject;

/// The service error for a disabled MPD service.
pub const MPD_DISABLED_ERROR: &str = "MPD is disabled";
/// The service error when MPD can connect to no server.
pub const MPD_CONNECTION_DOWN_ERROR: &str = "MPD connection is down";

/// The action-side MPD seam: server Actions use the daemon MPD service, and
/// CLI Actions use their own local service.
pub trait MpdActionHost: Send + Sync {
    /// Reads the current tagged session object for `d.mpd.session()`.
    fn session(&self) -> Result<SessionObject, String>;
    /// Checks that the service can take a command, without waiting.
    fn ready(&self) -> Result<(), String>;
    /// Runs one `d.mpd` command and waits for its answer.
    fn execute(&self, command: MpdCommand) -> Result<(), String>;
}

/// The host a VM uses when no MPD service exists.
struct DisabledMpdHost;

impl MpdActionHost for DisabledMpdHost {
    fn session(&self) -> Result<SessionObject, String> {
        Ok(SessionObject::Disabled)
    }

    fn ready(&self) -> Result<(), String> {
        Err(MPD_DISABLED_ERROR.to_string())
    }

    fn execute(&self, _command: MpdCommand) -> Result<(), String> {
        Err(MPD_DISABLED_ERROR.to_string())
    }
}

const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

/// Builds the `d.mpd` table and returns it. The caller installs the table only
/// inside one Action run.
pub(crate) fn build_mpd_table(
    lua: &Lua,
    config: &MpdConfig,
    host: Option<&Arc<dyn MpdActionHost>>,
) -> mlua::Result<Table> {
    let host: Arc<dyn MpdActionHost> =
        host.cloned().unwrap_or_else(|| Arc::new(DisabledMpdHost));
    let table = lua.create_table()?;
    let session = action_for(config, &host);
    table.set(
        "session",
        lua.create_function(move |lua, _args: Variadic<Value>| session.session(lua))?,
    )?;
    add_queue_commands(lua, &table, config, &host)?;
    add_player_commands(lua, &table, config, &host)?;
    add_settings_commands(lua, &table, config, &host)?;
    Ok(table)
}

fn action_for(config: &MpdConfig, host: &Arc<dyn MpdActionHost>) -> ActionMpd {
    ActionMpd {
        config: config.clone(),
        host: Arc::clone(host),
    }
}

fn add_command<F>(
    lua: &Lua,
    table: &Table,
    name: &'static str,
    action: ActionMpd,
    parse: F,
) -> mlua::Result<()>
where
    F: Fn(&ActionMpd, &Variadic<Value>) -> mlua::Result<()> + 'static,
{
    let function =
        lua.create_function(move |_lua, args: Variadic<Value>| parse(&action, &args))?;
    table.set(name, function)
}

fn add_queue_commands(
    lua: &Lua,
    table: &Table,
    config: &MpdConfig,
    host: &Arc<dyn MpdActionHost>,
) -> mlua::Result<()> {
    add_command(
        lua,
        table,
        "replace",
        action_for(config, host),
        ActionMpd::run,
    )?;
    add_command(
        lua,
        table,
        "add",
        action_for(config, host),
        ActionMpd::run_add,
    )?;
    add_command(
        lua,
        table,
        "remove",
        action_for(config, host),
        |action, args| {
            let id =
                expect_integer(args.first(), "d.mpd.remove", "id", MAX_SAFE_INTEGER)?;
            action.command(MpdCommand::Remove { id })
        },
    )?;
    add_command(
        lua,
        table,
        "move",
        action_for(config, host),
        |action, args| {
            let id = expect_integer(args.first(), "d.mpd.move", "id", MAX_SAFE_INTEGER)?;
            let position = expect_index(args.get(1), "d.mpd.move", "position")?;
            action.command(MpdCommand::Move { id, position })
        },
    )?;
    add_command(
        lua,
        table,
        "clear",
        action_for(config, host),
        |action, _args| action.command(MpdCommand::Clear),
    )?;
    add_command(
        lua,
        table,
        "shuffle",
        action_for(config, host),
        |action, _args| action.command(MpdCommand::Shuffle),
    )
}

fn add_player_commands(
    lua: &Lua,
    table: &Table,
    config: &MpdConfig,
    host: &Arc<dyn MpdActionHost>,
) -> mlua::Result<()> {
    add_command(
        lua,
        table,
        "play",
        action_for(config, host),
        |action, _args| action.command(MpdCommand::Play),
    )?;
    add_command(
        lua,
        table,
        "jump",
        action_for(config, host),
        |action, args| {
            let id = expect_integer(args.first(), "d.mpd.jump", "id", MAX_SAFE_INTEGER)?;
            action.command(MpdCommand::Jump { id })
        },
    )?;
    for name in ["pause", "resume", "stop", "next", "previous"] {
        add_command(
            lua,
            table,
            name,
            action_for(config, host),
            move |action, _args| {
                let command = match name {
                    "pause" => MpdCommand::Pause,
                    "resume" => MpdCommand::Resume,
                    "stop" => MpdCommand::Stop,
                    "next" => MpdCommand::Next,
                    _ => MpdCommand::Previous,
                };
                action.command(command)
            },
        )?;
    }
    add_command(
        lua,
        table,
        "seek",
        action_for(config, host),
        |action, args| {
            let absolute = expect_seconds(args.first(), "d.mpd.seek", "seconds")?;
            action.command(MpdCommand::Seek { absolute })
        },
    )?;
    add_command(
        lua,
        table,
        "seek_by",
        action_for(config, host),
        |action, args| {
            let (direction, amount) =
                expect_signed_seconds(args.first(), "d.mpd.seek_by", "seconds")?;
            action.command(MpdCommand::SeekBy { direction, amount })
        },
    )?;
    add_command(
        lua,
        table,
        "seek_id",
        action_for(config, host),
        |action, args| {
            let id =
                expect_integer(args.first(), "d.mpd.seek_id", "id", MAX_SAFE_INTEGER)?;
            let absolute = expect_seconds(args.get(1), "d.mpd.seek_id", "seconds")?;
            action.command(MpdCommand::SeekId { id, absolute })
        },
    )
}

fn add_settings_commands(
    lua: &Lua,
    table: &Table,
    config: &MpdConfig,
    host: &Arc<dyn MpdActionHost>,
) -> mlua::Result<()> {
    add_command(
        lua,
        table,
        "set_volume",
        action_for(config, host),
        |action, args| {
            let percent =
                expect_integer(args.first(), "d.mpd.set_volume", "percent", 100)?;
            action.command(MpdCommand::SetVolume {
                percent: percent as u8,
            })
        },
    )?;
    for (name, flag, build) in [
        (
            "set_repeat",
            "on",
            (|on: bool| MpdCommand::SetRepeat { on }) as fn(bool) -> MpdCommand,
        ),
        ("set_random", "on", |on| MpdCommand::SetRandom { on }),
        ("set_consume", "on", |on| MpdCommand::SetConsume { on }),
    ] {
        add_command(
            lua,
            table,
            name,
            action_for(config, host),
            move |action, args| {
                let on = expect_bool(args.first(), &format!("d.mpd.{name}"), flag)?;
                action.command(build(on))
            },
        )?;
    }
    add_command(
        lua,
        table,
        "set_single",
        action_for(config, host),
        |action, args| {
            let mode = expect_single(args.first(), "d.mpd.set_single", "mode")?;
            action.command(MpdCommand::SetSingle { mode })
        },
    )?;
    add_command(
        lua,
        table,
        "set_crossfade",
        action_for(config, host),
        |action, args| {
            let duration =
                expect_seconds(args.first(), "d.mpd.set_crossfade", "seconds")?;
            action.command(MpdCommand::SetCrossfade { duration })
        },
    )?;
    add_command(
        lua,
        table,
        "set_replay_gain",
        action_for(config, host),
        |action, args| {
            let mode = expect_replay_gain(args.first(), "d.mpd.set_replay_gain", "mode")?;
            action.command(MpdCommand::SetReplayGain { mode })
        },
    )
}

#[derive(Clone)]
struct ActionMpd {
    config: MpdConfig,
    host: Arc<dyn MpdActionHost>,
}

impl ActionMpd {
    fn session(&self, lua: &Lua) -> mlua::Result<Value> {
        let session = self
            .host
            .session()
            .map_err(|error| mlua::Error::runtime(format!("d.mpd.session: {error}")))?;
        lua.to_value_with(&session, serialize_options())
            .map_err(mlua::Error::external)
    }

    fn ready(&self, function: &str) -> mlua::Result<()> {
        self.host
            .ready()
            .map_err(|error| mlua::Error::runtime(format!("{function}: {error}")))
    }

    fn execute(&self, function: &str, command: MpdCommand) -> mlua::Result<()> {
        self.host
            .execute(command)
            .map_err(|error| mlua::Error::runtime(format!("{function}: {error}")))
    }

    fn command(&self, command: MpdCommand) -> mlua::Result<()> {
        let function = format!("d.mpd.{}", command.operation());
        self.ready(&function)?;
        self.execute(&function, command)
    }

    fn run(&self, args: &Variadic<Value>) -> mlua::Result<()> {
        let paths = expect_paths(args.first(), "d.mpd.replace", "paths")?;
        let start =
            expect_position_option(args.get(1), "d.mpd.replace", "options", "start")?
                .unwrap_or(0);
        self.ready("d.mpd.replace")?;
        let uris = self.translate_paths("d.mpd.replace", &paths)?;
        self.execute("d.mpd.replace", MpdCommand::Replace { uris, start })
    }

    fn run_add(&self, args: &Variadic<Value>) -> mlua::Result<()> {
        let paths = expect_paths(args.first(), "d.mpd.add", "paths")?;
        let at = expect_position_option(args.get(1), "d.mpd.add", "options", "at")?;
        self.ready("d.mpd.add")?;
        let uris = self.translate_paths("d.mpd.add", &paths)?;
        self.execute("d.mpd.add", MpdCommand::Add { uris, at })
    }

    fn translate_paths(
        &self,
        function: &str,
        paths: &[String],
    ) -> mlua::Result<Vec<String>> {
        let base = self
            .config
            .music_directory_path()
            .map_err(|error| mlua::Error::runtime(format!("{function}: {error}")))?;

        paths
            .iter()
            .map(|path| translate_path(function, path, &base))
            .collect()
    }
}

fn translate_path(function: &str, path: &str, base: &Path) -> mlua::Result<String> {
    if crate::session::is_remote_url(path) {
        return Ok(path.to_string());
    }

    let target = Path::new(path);
    if !target.is_absolute() {
        return Err(outside_error(function, path, base));
    }
    let normalized = lexical_normalize(target);
    let relative = normalized
        .strip_prefix(base)
        .map_err(|_| outside_error(function, path, base))?;
    let text = relative.to_str().ok_or_else(|| {
        mlua::Error::runtime(format!("{function}: path '{path}' is not UTF-8"))
    })?;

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

fn outside_error(function: &str, path: &str, base: &Path) -> mlua::Error {
    mlua::Error::runtime(format!(
        "{function}: path '{path}' is outside mpd.music_directory '{}'",
        base.display()
    ))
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

fn expect_number(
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

fn expect_seconds(
    value: Option<&Value>,
    function: &str,
    argument: &str,
) -> mlua::Result<Duration> {
    let number = expect_number(value, function, argument)?;
    if number < 0.0 {
        return Err(arg_error(function, argument, "a non-negative number"));
    }
    Duration::try_from_secs_f64(number)
        .map_err(|_| arg_error(function, argument, "a finite non-negative number"))
}

fn expect_signed_seconds(
    value: Option<&Value>,
    function: &str,
    argument: &str,
) -> mlua::Result<(SeekDirection, Duration)> {
    let number = expect_number(value, function, argument)?;
    let direction = if number >= 0.0 {
        SeekDirection::Forward
    } else {
        SeekDirection::Backward
    };
    let amount = Duration::try_from_secs_f64(number.abs())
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

fn expect_string(
    value: Option<&Value>,
    function: &str,
    argument: &str,
) -> mlua::Result<String> {
    match value.cloned().unwrap_or(Value::Nil) {
        Value::String(text) => text
            .to_str()
            .map(|s| s.to_string())
            .map_err(|_| arg_error(function, argument, "a UTF-8 string")),
        _ => Err(arg_error(function, argument, "a string")),
    }
}

fn expect_single(
    value: Option<&Value>,
    function: &str,
    argument: &str,
) -> mlua::Result<SingleMode> {
    let mode = expect_string(value, function, argument)?;
    match mode.as_str() {
        "disabled" => Ok(SingleMode::Disabled),
        "enabled" => Ok(SingleMode::Enabled),
        "oneshot" => Ok(SingleMode::Oneshot),
        _ => Err(arg_error(
            function,
            argument,
            "one of 'disabled', 'enabled', or 'oneshot'",
        )),
    }
}

fn expect_replay_gain(
    value: Option<&Value>,
    function: &str,
    argument: &str,
) -> mlua::Result<ReplayGainMode> {
    let mode = expect_string(value, function, argument)?;
    match mode.as_str() {
        "off" => Ok(ReplayGainMode::Off),
        "track" => Ok(ReplayGainMode::Track),
        "album" => Ok(ReplayGainMode::Album),
        "auto" => Ok(ReplayGainMode::Auto),
        _ => Err(arg_error(
            function,
            argument,
            "one of 'off', 'track', 'album', or 'auto'",
        )),
    }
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
