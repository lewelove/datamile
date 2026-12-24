use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use datamile_mpd::{MpdCommand, MpdConfig, ReplayGainMode, SeekDirection, SingleMode};
use datamile_stdlib::serialize_options;
use mlua::{Lua, LuaSerdeExt, Table, Value, Variadic};

use crate::session::SessionObject;

/// The action-side MPD seam: server Actions use the daemon MPD actor, and CLI
/// Actions use their own local actor.
pub trait MpdActionHost: Send + Sync {
    /// Builds the current session object for `d.mpd.state()`.
    fn session(&self) -> Result<SessionObject, String>;
    /// Runs one `d.mpd` command and waits for its answer.
    fn execute(&self, command: MpdCommand) -> Result<(), String>;
}

const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

/// Builds the `d.mpd` table and returns it. The caller installs the table only
/// while one Action runs, so compile and Logic hooks never see it.
pub(crate) fn build_mpd_table(
    lua: &Lua,
    config: &MpdConfig,
    host: Option<&Arc<dyn MpdActionHost>>,
) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let state = action_for(config, host);
    table.set(
        "state",
        lua.create_function(move |lua, _args: Variadic<Value>| state.state(lua))?,
    )?;
    add_queue_commands(lua, &table, config, host)?;
    add_player_commands(lua, &table, config, host)?;
    add_settings_commands(lua, &table, config, host)?;
    Ok(table)
}

fn action_for(config: &MpdConfig, host: Option<&Arc<dyn MpdActionHost>>) -> ActionMpd {
    ActionMpd {
        config: config.clone(),
        host: host.cloned(),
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
    host: Option<&Arc<dyn MpdActionHost>>,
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
            action.ensure_enabled("d.mpd.remove")?;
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
            action.ensure_enabled("d.mpd.move")?;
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
        |action, _args| {
            action.ensure_enabled("d.mpd.clear")?;
            action.command(MpdCommand::Clear)
        },
    )?;
    add_command(
        lua,
        table,
        "shuffle",
        action_for(config, host),
        |action, _args| {
            action.ensure_enabled("d.mpd.shuffle")?;
            action.command(MpdCommand::Shuffle)
        },
    )
}

fn add_player_commands(
    lua: &Lua,
    table: &Table,
    config: &MpdConfig,
    host: Option<&Arc<dyn MpdActionHost>>,
) -> mlua::Result<()> {
    add_command(
        lua,
        table,
        "play",
        action_for(config, host),
        |action, _args| {
            action.ensure_enabled("d.mpd.play")?;
            action.command(MpdCommand::Play)
        },
    )?;
    add_command(
        lua,
        table,
        "jump",
        action_for(config, host),
        |action, args| {
            action.ensure_enabled("d.mpd.jump")?;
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
                action.ensure_enabled(&format!("d.mpd.{name}"))?;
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
            action.ensure_enabled("d.mpd.seek")?;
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
            action.ensure_enabled("d.mpd.seek_by")?;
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
            action.ensure_enabled("d.mpd.seek_id")?;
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
    host: Option<&Arc<dyn MpdActionHost>>,
) -> mlua::Result<()> {
    add_command(
        lua,
        table,
        "set_volume",
        action_for(config, host),
        |action, args| {
            action.ensure_enabled("d.mpd.set_volume")?;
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
                action.ensure_enabled(&format!("d.mpd.{name}"))?;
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
            action.ensure_enabled("d.mpd.set_single")?;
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
            action.ensure_enabled("d.mpd.set_crossfade")?;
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
            action.ensure_enabled("d.mpd.set_replay_gain")?;
            let mode = expect_replay_gain(args.first(), "d.mpd.set_replay_gain", "mode")?;
            action.command(MpdCommand::SetReplayGain { mode })
        },
    )
}

#[derive(Clone)]
struct ActionMpd {
    config: MpdConfig,
    host: Option<Arc<dyn MpdActionHost>>,
}

impl ActionMpd {
    fn ensure_enabled(&self, function: &str) -> mlua::Result<()> {
        if self.config.enabled {
            return Ok(());
        }
        Err(mlua::Error::runtime(format!("{function}: MPD is disabled")))
    }

    fn host(&self, function: &str) -> mlua::Result<&Arc<dyn MpdActionHost>> {
        self.host.as_ref().ok_or_else(|| {
            mlua::Error::runtime(format!("{function}: MPD connection is down"))
        })
    }

    fn state(&self, lua: &Lua) -> mlua::Result<Value> {
        self.ensure_enabled("d.mpd.state")?;
        let session = self
            .host("d.mpd.state")?
            .session()
            .map_err(|error| mlua::Error::runtime(format!("d.mpd.state: {error}")))?;
        lua.to_value_with(&session, serialize_options())
            .map_err(mlua::Error::external)
    }

    fn command(&self, command: MpdCommand) -> mlua::Result<()> {
        let function = format!("d.mpd.{}", command.operation());
        self.ensure_enabled(&function)?;
        self.host(&function)?
            .execute(command)
            .map_err(|error| mlua::Error::runtime(format!("{function}: {error}")))
    }

    fn run(&self, args: &Variadic<Value>) -> mlua::Result<()> {
        self.ensure_enabled("d.mpd.replace")?;
        let paths = expect_paths(args.first(), "d.mpd.replace", "paths")?;
        let start =
            expect_position_option(args.get(1), "d.mpd.replace", "options", "start")?
                .unwrap_or(0);
        let uris = self.translate_paths("d.mpd.replace", &paths)?;
        self.command(MpdCommand::Replace { uris, start })
    }

    fn run_add(&self, args: &Variadic<Value>) -> mlua::Result<()> {
        self.ensure_enabled("d.mpd.add")?;
        let paths = expect_paths(args.first(), "d.mpd.add", "paths")?;
        let at = expect_position_option(args.get(1), "d.mpd.add", "options", "at")?;
        let uris = self.translate_paths("d.mpd.add", &paths)?;
        self.command(MpdCommand::Add { uris, at })
    }

    fn translate_paths(
        &self,
        function: &str,
        paths: &[String],
    ) -> mlua::Result<Vec<String>> {
        if !self.config.enabled {
            return Err(mlua::Error::runtime(format!("{function}: MPD is disabled")));
        }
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
