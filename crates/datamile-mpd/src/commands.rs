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
use serde::{Deserialize, Serialize};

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
pub enum MpdCommand {
    Replace {
        uris: Vec<String>,
        start: usize,
    },
    Add {
        uris: Vec<String>,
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

/// Runs one command through `mpd_client` on the actor's connected client.
pub(crate) async fn execute_command(client: &Client, command: MpdCommand) -> Result<()> {
    match command {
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
    }
}

async fn execute_queue(client: &Client, command: MpdCommand) -> Result<()> {
    match command {
        MpdCommand::Replace { uris, start } => replace_queue(client, &uris, start).await,
        MpdCommand::Add { uris, at } => add_to_queue(client, &uris, at).await,
        MpdCommand::Remove { id } => client
            .command(Delete::id(SongId(id)))
            .await
            .context("remove failed")
            .map(drop),
        MpdCommand::Move { id, position } => client
            .command(Move::id(SongId(id)).to_position(SongPosition(position)))
            .await
            .context("move failed")
            .map(drop),
        MpdCommand::Clear => client
            .command(ClearQueue)
            .await
            .context("clear failed")
            .map(drop),
        MpdCommand::Shuffle => client
            .command(Shuffle::all())
            .await
            .context("shuffle failed")
            .map(drop),
        _ => unreachable!("execute_queue received a non-queue command"),
    }
}

async fn replace_queue(client: &Client, uris: &[String], start: usize) -> Result<()> {
    let mut list = RawCommandList::new(RawCommand::new("clear"));
    for uri in uris {
        list.add(Add::uri(uri).command());
    }
    list.add(Play::song(Song::Position(SongPosition(start))).command());
    client
        .raw_command_list(list)
        .await
        .context("replace failed")?;
    Ok(())
}

async fn add_to_queue(client: &Client, uris: &[String], at: Option<usize>) -> Result<()> {
    let Some((first, rest)) = uris.split_first() else {
        return Ok(());
    };
    let first_add = match at {
        Some(position) => Add::uri(first).at(SongPosition(position)),
        None => Add::uri(first),
    };
    let mut list = RawCommandList::new(first_add.command());
    for (index, uri) in rest.iter().enumerate() {
        let command = match at {
            Some(position) => Add::uri(uri).at(SongPosition(position + index + 1)),
            None => Add::uri(uri),
        };
        list.add(command.command());
    }
    client.raw_command_list(list).await.context("add failed")?;
    Ok(())
}

async fn execute_player(client: &Client, command: MpdCommand) -> Result<()> {
    match command {
        MpdCommand::Play => client
            .command(Play::current())
            .await
            .context("play failed")
            .map(drop),
        MpdCommand::Jump { id } => client
            .command(Play::song(Song::Id(SongId(id))))
            .await
            .context("jump failed")
            .map(drop),
        MpdCommand::Pause => client
            .command(SetPause(true))
            .await
            .context("pause failed")
            .map(drop),
        MpdCommand::Resume => client
            .command(SetPause(false))
            .await
            .context("resume failed")
            .map(drop),
        MpdCommand::Stop => client.command(Stop).await.context("stop failed").map(drop),
        MpdCommand::Next => client.command(Next).await.context("next failed").map(drop),
        MpdCommand::Previous => client
            .command(Previous)
            .await
            .context("previous failed")
            .map(drop),
        MpdCommand::Seek { absolute } => client
            .command(Seek(SeekMode::Absolute(absolute)))
            .await
            .context("seek failed")
            .map(drop),
        MpdCommand::SeekBy { direction, amount } => {
            let mode = match direction {
                SeekDirection::Forward => SeekMode::Forward(amount),
                SeekDirection::Backward => SeekMode::Backward(amount),
            };
            client
                .command(Seek(mode))
                .await
                .context("seek_by failed")
                .map(drop)
        }
        MpdCommand::SeekId { id, absolute } => client
            .command(SeekTo(Song::Id(SongId(id)), absolute))
            .await
            .context("seek_id failed")
            .map(drop),
        _ => unreachable!("execute_player received a non-player command"),
    }
}

async fn execute_settings(client: &Client, command: MpdCommand) -> Result<()> {
    match command {
        MpdCommand::SetVolume { percent } => client
            .command(SetVolume(percent))
            .await
            .context("set_volume failed")
            .map(drop),
        MpdCommand::SetRepeat { on } => client
            .command(SetRepeat(on))
            .await
            .context("set_repeat failed")
            .map(drop),
        MpdCommand::SetRandom { on } => client
            .command(SetRandom(on))
            .await
            .context("set_random failed")
            .map(drop),
        MpdCommand::SetSingle { mode } => client
            .command(SetSingle(mode.into()))
            .await
            .context("set_single failed")
            .map(drop),
        MpdCommand::SetConsume { on } => client
            .command(SetConsume(on))
            .await
            .context("set_consume failed")
            .map(drop),
        MpdCommand::SetCrossfade { duration } => client
            .command(Crossfade(duration))
            .await
            .context("set_crossfade failed")
            .map(drop),
        MpdCommand::SetReplayGain { mode } => client
            .command(SetReplayGainMode(mode.into()))
            .await
            .context("set_replay_gain failed")
            .map(drop),
        _ => unreachable!("execute_settings received a non-settings command"),
    }
}
