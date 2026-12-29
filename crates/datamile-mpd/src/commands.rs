use std::time::Duration;

use anyhow::{Context, Result};
use mpd_client::Client;
use mpd_client::commands::{
    Add, ClearQueue, Command, Crossfade, Delete, Move, Next, Play, Previous, Seek,
    SeekMode, SeekTo, SetConsume, SetPause, SetRandom, SetRepeat, SetReplayGainMode,
    SetSingle, SetVolume, Shuffle, Song, SongId, SongPosition, Stop,
};
use mpd_client::protocol::command::{
    Command as RawCommand, CommandList as RawCommandList,
};
use serde::de::Error as _;
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The method name every `mpd_command` control request carries.
pub const MPD_COMMAND_METHOD: &str = "mpd_command";

/// The `single` modes exposed by `d.mpd.set_single`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SingleMode {
    Disabled,
    Enabled,
    Oneshot,
}

impl From<SingleMode> for mpd_client::commands::SingleMode {
    fn from(mode: SingleMode) -> Self {
        match mode {
            SingleMode::Disabled => Self::Disabled,
            SingleMode::Enabled => Self::Enabled,
            SingleMode::Oneshot => Self::Oneshot,
        }
    }
}

/// The replay gain modes exposed by `d.mpd.set_replay_gain`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplayGainMode {
    Off,
    Track,
    Album,
    Auto,
}

impl From<ReplayGainMode> for mpd_client::commands::ReplayGainMode {
    fn from(mode: ReplayGainMode) -> Self {
        match mode {
            ReplayGainMode::Off => Self::Off,
            ReplayGainMode::Track => Self::Track,
            ReplayGainMode::Album => Self::Album,
            ReplayGainMode::Auto => Self::Auto,
        }
    }
}

/// The direction of a relative seek.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeekDirection {
    Forward,
    Backward,
}

/// One queue, player, or settings command.
///
/// Every `d.mpd` variant maps to one `mpd_client 1.4.1` command or command
/// list. The actor owns the connection and turns a successful command into one
/// raw sample; a failed command returns an error and no sample.
#[derive(Clone, Debug, PartialEq)]
pub enum MpdCommand {
    Replace {
        paths: Vec<String>,
        start: usize,
    },
    Add {
        paths: Vec<String>,
        at: Option<usize>,
    },
    Remove {
        id: u64,
    },
    Move {
        id: u64,
        position: usize,
    },
    Clear,
    Shuffle,
    Play,
    Jump {
        id: u64,
    },
    Pause,
    Resume,
    Stop,
    Next,
    Previous,
    Seek {
        absolute: Duration,
    },
    SeekBy {
        direction: SeekDirection,
        amount: Duration,
    },
    SeekId {
        id: u64,
        absolute: Duration,
    },
    SetVolume {
        percent: u8,
    },
    SetRepeat {
        on: bool,
    },
    SetRandom {
        on: bool,
    },
    SetSingle {
        mode: SingleMode,
    },
    SetConsume {
        on: bool,
    },
    SetCrossfade {
        duration: Duration,
    },
    SetReplayGain {
        mode: ReplayGainMode,
    },
}

impl MpdCommand {
    /// The operation name used in connection and command error messages.
    #[must_use]
    pub const fn operation(&self) -> &'static str {
        match self {
            Self::Replace { .. } => "replace",
            Self::Add { .. } => "add",
            Self::Remove { .. } => "remove",
            Self::Move { .. } => "move",
            Self::Clear => "clear",
            Self::Shuffle => "shuffle",
            Self::Play => "play",
            Self::Jump { .. } => "jump",
            Self::Pause => "pause",
            Self::Resume => "resume",
            Self::Stop => "stop",
            Self::Next => "next",
            Self::Previous => "previous",
            Self::Seek { .. } => "seek",
            Self::SeekBy { .. } => "seek_by",
            Self::SeekId { .. } => "seek_id",
            Self::SetVolume { .. } => "set_volume",
            Self::SetRepeat { .. } => "set_repeat",
            Self::SetRandom { .. } => "set_random",
            Self::SetSingle { .. } => "set_single",
            Self::SetConsume { .. } => "set_consume",
            Self::SetCrossfade { .. } => "set_crossfade",
            Self::SetReplayGain { .. } => "set_replay_gain",
        }
    }
}

const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

fn mpd_command_method() -> String {
    MPD_COMMAND_METHOD.to_string()
}

impl Serialize for MpdCommand {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("method", MPD_COMMAND_METHOD)?;
        map.serialize_entry("function", self.operation())?;

        match self {
            Self::Replace { paths, start } => {
                map.serialize_entry("paths", paths)?;
                map.serialize_entry("start", start)?;
            }
            Self::Add { paths, at } => {
                map.serialize_entry("paths", paths)?;
                if let Some(at) = at {
                    map.serialize_entry("at", at)?;
                }
            }
            Self::Remove { id } | Self::Jump { id } => {
                map.serialize_entry("id", id)?;
            }
            Self::Move { id, position } => {
                map.serialize_entry("id", id)?;
                map.serialize_entry("position", position)?;
            }
            Self::Clear
            | Self::Shuffle
            | Self::Play
            | Self::Pause
            | Self::Resume
            | Self::Stop
            | Self::Next
            | Self::Previous => {}
            Self::Seek { absolute } => {
                map.serialize_entry("seconds", &absolute.as_secs_f64())?;
            }
            Self::SeekBy { direction, amount } => {
                let seconds = match direction {
                    SeekDirection::Forward => amount.as_secs_f64(),
                    SeekDirection::Backward => -amount.as_secs_f64(),
                };
                map.serialize_entry("seconds", &seconds)?;
            }
            Self::SeekId { id, absolute } => {
                map.serialize_entry("id", id)?;
                map.serialize_entry("seconds", &absolute.as_secs_f64())?;
            }
            Self::SetVolume { percent } => {
                map.serialize_entry("percent", percent)?;
            }
            Self::SetRepeat { on } | Self::SetRandom { on } | Self::SetConsume { on } => {
                map.serialize_entry("on", on)?;
            }
            Self::SetSingle { mode } => {
                map.serialize_entry(
                    "mode",
                    match mode {
                        SingleMode::Disabled => "disabled",
                        SingleMode::Enabled => "enabled",
                        SingleMode::Oneshot => "oneshot",
                    },
                )?;
            }
            Self::SetCrossfade { duration } => {
                map.serialize_entry("seconds", &duration.as_secs_f64())?;
            }
            Self::SetReplayGain { mode } => {
                map.serialize_entry(
                    "mode",
                    match mode {
                        ReplayGainMode::Off => "off",
                        ReplayGainMode::Track => "track",
                        ReplayGainMode::Album => "album",
                        ReplayGainMode::Auto => "auto",
                    },
                )?;
            }
        }

        map.end()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMpdCommand {
    #[serde(default = "mpd_command_method")]
    method: String,
    function: String,
    #[serde(default)]
    paths: Option<Vec<String>>,
    #[serde(default)]
    start: Option<usize>,
    #[serde(default)]
    at: Option<usize>,
    #[serde(default)]
    id: Option<u64>,
    #[serde(default)]
    position: Option<usize>,
    #[serde(default)]
    seconds: Option<f64>,
    #[serde(default)]
    percent: Option<u8>,
    #[serde(default)]
    on: Option<bool>,
    #[serde(default)]
    mode: Option<String>,
}

impl<'de> Deserialize<'de> for MpdCommand {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = RawMpdCommand::deserialize(deserializer)?;

        raw.into_command().map_err(|message| {
            let (field, tail) = message.split_once(": ").unwrap_or(("method", &message));
            D::Error::custom(format!("`{field}`: {tail}"))
        })
    }
}

impl RawMpdCommand {
    fn into_command(self) -> Result<MpdCommand, String> {
        if self.method != MPD_COMMAND_METHOD {
            return Err(format!(
                "method: expected '{MPD_COMMAND_METHOD}', got '{}'",
                self.method
            ));
        }

        let function = self.function.clone();
        match function.as_str() {
            "replace" => self.replace_command(),
            "add" => self.add_command(),
            "remove" => self.remove_command(),
            "move" => self.move_command(),
            "clear" => self.no_fields("clear", MpdCommand::Clear),
            "shuffle" => self.no_fields("shuffle", MpdCommand::Shuffle),
            "play" => self.no_fields("play", MpdCommand::Play),
            "jump" => self.jump_command(),
            "pause" => self.no_fields("pause", MpdCommand::Pause),
            "resume" => self.no_fields("resume", MpdCommand::Resume),
            "stop" => self.no_fields("stop", MpdCommand::Stop),
            "next" => self.no_fields("next", MpdCommand::Next),
            "previous" => self.no_fields("previous", MpdCommand::Previous),
            "seek" => self.seek_command(),
            "seek_by" => self.seek_by_command(),
            "seek_id" => self.seek_id_command(),
            "set_volume" => self.set_volume_command(),
            "set_repeat" => Ok(MpdCommand::SetRepeat {
                on: self.switch_value("set_repeat")?,
            }),
            "set_random" => Ok(MpdCommand::SetRandom {
                on: self.switch_value("set_random")?,
            }),
            "set_consume" => Ok(MpdCommand::SetConsume {
                on: self.switch_value("set_consume")?,
            }),
            "set_single" => self.set_single_command(),
            "set_crossfade" => self.set_crossfade_command(),
            "set_replay_gain" => self.set_replay_gain_command(),
            _ => Err(format!("function: unknown function '{}'", self.function)),
        }
    }

    fn replace_command(self) -> Result<MpdCommand, String> {
        self.reject_unexpected("replace", &["paths", "start"])?;
        let paths = required(self.paths, "paths", "replace")?;
        let start = required_index(self.start, "start", "replace")?;
        Ok(MpdCommand::Replace { paths, start })
    }

    fn add_command(self) -> Result<MpdCommand, String> {
        self.reject_unexpected("add", &["paths", "at"])?;
        let paths = required(self.paths, "paths", "add")?;
        let at = match self.at {
            Some(at) => Some(checked_index(at, "at")?),
            None => None,
        };
        Ok(MpdCommand::Add { paths, at })
    }

    fn remove_command(self) -> Result<MpdCommand, String> {
        self.reject_unexpected("remove", &[])?;
        let id = required_id(self.id, "id", "remove")?;
        Ok(MpdCommand::Remove { id })
    }

    fn move_command(self) -> Result<MpdCommand, String> {
        self.reject_unexpected("move", &["id", "position"])?;
        let id = required_id(self.id, "id", "move")?;
        let position = required_index(self.position, "position", "move")?;
        Ok(MpdCommand::Move { id, position })
    }

    fn jump_command(self) -> Result<MpdCommand, String> {
        self.reject_unexpected("jump", &["id"])?;
        let id = required_id(self.id, "id", "jump")?;
        Ok(MpdCommand::Jump { id })
    }

    fn seek_command(self) -> Result<MpdCommand, String> {
        self.reject_unexpected("seek", &["seconds"])?;
        let absolute = required_seconds(self.seconds, "seconds", "seek")?;
        Ok(MpdCommand::Seek { absolute })
    }

    fn seek_by_command(self) -> Result<MpdCommand, String> {
        self.reject_unexpected("seek_by", &["seconds"])?;
        let value = required(self.seconds, "seconds", "seek_by")?;
        let (direction, amount) = signed_seconds(value)?;
        Ok(MpdCommand::SeekBy { direction, amount })
    }

    fn seek_id_command(self) -> Result<MpdCommand, String> {
        self.reject_unexpected("seek_id", &["id", "seconds"])?;
        let id = required_id(self.id, "id", "seek_id")?;
        let absolute = required_seconds(self.seconds, "seconds", "seek_id")?;
        Ok(MpdCommand::SeekId { id, absolute })
    }

    fn set_volume_command(self) -> Result<MpdCommand, String> {
        self.reject_unexpected("set_volume", &["percent"])?;
        let percent = required(self.percent, "percent", "set_volume")?;
        if percent > 100 {
            return Err(format!("percent: value {percent} is outside 0..=100"));
        }
        Ok(MpdCommand::SetVolume { percent })
    }

    fn set_single_command(self) -> Result<MpdCommand, String> {
        self.reject_unexpected("set_single", &["mode"])?;
        let mode = required(self.mode, "mode", "set_single")?;
        let mode = match mode.as_str() {
            "disabled" => SingleMode::Disabled,
            "enabled" => SingleMode::Enabled,
            "oneshot" => SingleMode::Oneshot,
            _ => {
                return Err(format!(
                    "mode: expected disabled, enabled, or oneshot, got '{mode}'"
                ));
            }
        };
        Ok(MpdCommand::SetSingle { mode })
    }

    fn set_crossfade_command(self) -> Result<MpdCommand, String> {
        self.reject_unexpected("set_crossfade", &["seconds"])?;
        let duration = required_seconds(self.seconds, "seconds", "set_crossfade")?;
        Ok(MpdCommand::SetCrossfade { duration })
    }

    fn set_replay_gain_command(self) -> Result<MpdCommand, String> {
        self.reject_unexpected("set_replay_gain", &["mode"])?;
        let mode = required(self.mode, "mode", "set_replay_gain")?;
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
        Ok(MpdCommand::SetReplayGain { mode })
    }

    fn no_fields(
        &self,
        function: &str,
        command: MpdCommand,
    ) -> Result<MpdCommand, String> {
        self.reject_unexpected(function, &[])?;
        Ok(command)
    }

    fn switch_value(&self, function: &str) -> Result<bool, String> {
        self.reject_unexpected(function, &["on"])?;
        required(self.on, "on", function)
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

type CommandResult = std::result::Result<(), mpd_client::client::CommandError>;

/// Runs one command through `mpd_client` on the actor's connected client.
pub(crate) async fn execute_command(client: &Client, command: MpdCommand) -> Result<()> {
    let operation = command.operation();
    let result = match command {
        command @ (MpdCommand::Replace { .. }
        | MpdCommand::Add { .. }
        | MpdCommand::Remove { .. }
        | MpdCommand::Move { .. }
        | MpdCommand::Clear
        | MpdCommand::Shuffle) => execute_queue(client, command).await,
        command @ (MpdCommand::Play
        | MpdCommand::Jump { .. }
        | MpdCommand::Pause
        | MpdCommand::Resume
        | MpdCommand::Stop
        | MpdCommand::Next
        | MpdCommand::Previous
        | MpdCommand::Seek { .. }
        | MpdCommand::SeekBy { .. }
        | MpdCommand::SeekId { .. }) => execute_player(client, command).await,
        command @ (MpdCommand::SetVolume { .. }
        | MpdCommand::SetRepeat { .. }
        | MpdCommand::SetRandom { .. }
        | MpdCommand::SetSingle { .. }
        | MpdCommand::SetConsume { .. }
        | MpdCommand::SetCrossfade { .. }
        | MpdCommand::SetReplayGain { .. }) => execute_settings(client, command).await,
    };

    result.with_context(|| format!("{operation} failed"))
}

async fn execute_queue(client: &Client, command: MpdCommand) -> CommandResult {
    match command {
        MpdCommand::Replace { paths, start } => {
            replace_queue(client, &paths, start).await
        }
        MpdCommand::Add { paths, at } => add_to_queue(client, &paths, at).await,
        MpdCommand::Remove { id } => {
            client.command(Delete::id(SongId(id))).await.map(drop)
        }
        MpdCommand::Move { id, position } => client
            .command(Move::id(SongId(id)).to_position(SongPosition(position)))
            .await
            .map(drop),
        MpdCommand::Clear => client.command(ClearQueue).await.map(drop),
        MpdCommand::Shuffle => client.command(Shuffle::all()).await.map(drop),
        _ => unreachable!("execute_queue received a non-queue command"),
    }
}

async fn execute_player(client: &Client, command: MpdCommand) -> CommandResult {
    match command {
        MpdCommand::Play => client.command(Play::current()).await.map(drop),
        MpdCommand::Jump { id } => client
            .command(Play::song(Song::Id(SongId(id))))
            .await
            .map(drop),
        MpdCommand::Pause => client.command(SetPause(true)).await.map(drop),
        MpdCommand::Resume => client.command(SetPause(false)).await.map(drop),
        MpdCommand::Stop => client.command(Stop).await.map(drop),
        MpdCommand::Next => client.command(Next).await.map(drop),
        MpdCommand::Previous => client.command(Previous).await.map(drop),
        MpdCommand::Seek { absolute } => client
            .command(Seek(SeekMode::Absolute(absolute)))
            .await
            .map(drop),
        MpdCommand::SeekBy { direction, amount } => {
            let mode = match direction {
                SeekDirection::Forward => SeekMode::Forward(amount),
                SeekDirection::Backward => SeekMode::Backward(amount),
            };
            client.command(Seek(mode)).await.map(drop)
        }
        MpdCommand::SeekId { id, absolute } => client
            .command(SeekTo(Song::Id(SongId(id)), absolute))
            .await
            .map(drop),
        _ => unreachable!("execute_player received a non-player command"),
    }
}

async fn execute_settings(client: &Client, command: MpdCommand) -> CommandResult {
    match command {
        MpdCommand::SetVolume { percent } => {
            client.command(SetVolume(percent)).await.map(drop)
        }
        MpdCommand::SetRepeat { on } => client.command(SetRepeat(on)).await.map(drop),
        MpdCommand::SetRandom { on } => client.command(SetRandom(on)).await.map(drop),
        MpdCommand::SetSingle { mode } => {
            client.command(SetSingle(mode.into())).await.map(drop)
        }
        MpdCommand::SetConsume { on } => client.command(SetConsume(on)).await.map(drop),
        MpdCommand::SetCrossfade { duration } => {
            client.command(Crossfade(duration)).await.map(drop)
        }
        MpdCommand::SetReplayGain { mode } => client
            .command(SetReplayGainMode(mode.into()))
            .await
            .map(drop),
        _ => unreachable!("execute_settings received a non-settings command"),
    }
}

async fn replace_queue(
    client: &Client,
    paths: &[String],
    start: usize,
) -> std::result::Result<(), mpd_client::client::CommandError> {
    let mut list = RawCommandList::new(RawCommand::new("clear"));
    for path in paths {
        list.add(Add::uri(path).command());
    }
    list.add(Play::song(Song::Position(SongPosition(start))).command());
    client.raw_command_list(list).await.map(drop)
}

async fn add_to_queue(
    client: &Client,
    paths: &[String],
    at: Option<usize>,
) -> std::result::Result<(), mpd_client::client::CommandError> {
    let Some((first, rest)) = paths.split_first() else {
        return Ok(());
    };
    let first_add = match at {
        Some(position) => Add::uri(first).at(SongPosition(position)),
        None => Add::uri(first),
    };
    let mut list = RawCommandList::new(first_add.command());
    for (index, path) in rest.iter().enumerate() {
        let command = match at {
            Some(position) => Add::uri(path).at(SongPosition(position + index + 1)),
            None => Add::uri(path),
        };
        list.add(command.command());
    }
    client.raw_command_list(list).await.map(drop)
}
