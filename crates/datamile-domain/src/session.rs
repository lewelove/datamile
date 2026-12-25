use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result};
use datamile_logic::OwnerTarget;
use datamile_mpd::{MpdSample, PlayerState, SingleMode};
use serde::ser::SerializeStruct;
use serde::{Serialize, Serializer};

/// One queue item in the session object sent to clients and `d.mpd.session()`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SessionItem {
    pub id: u64,
    pub position: usize,
    pub path: String,
    pub duration: Option<f64>,
    pub tags: std::collections::BTreeMap<String, Vec<String>>,
    pub owners: Vec<OwnerTarget>,
}

/// The current queue item pointer in the session object.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct SessionCurrent {
    pub position: usize,
    pub id: u64,
}

/// The connected player fields of one session object.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PlayerSession {
    pub state: PlayerState,
    pub volume: u8,
    pub repeat: bool,
    pub random: bool,
    pub single: SingleMode,
    pub consume: bool,
    pub crossfade: f64,
    pub elapsed: f64,
    pub duration: Option<f64>,
    pub current: Option<SessionCurrent>,
    pub items: Vec<SessionItem>,
}

impl PlayerSession {
    /// Whether every field except `elapsed` is equal.
    #[must_use]
    pub(crate) fn same_content_except_elapsed(&self, other: &Self) -> bool {
        self.state == other.state
            && self.volume == other.volume
            && self.repeat == other.repeat
            && self.random == other.random
            && self.single == other.single
            && self.consume == other.consume
            && self.crossfade.to_bits() == other.crossfade.to_bits()
            && self.duration == other.duration
            && self.current == other.current
            && self.items == other.items
    }
}

/// The tagged session object carried by session frames and `d.mpd.session()`.
#[derive(Clone, Debug, PartialEq)]
pub enum SessionObject {
    Disabled,
    Unavailable,
    Player(PlayerSession),
}

impl SessionObject {
    /// The player fields, when the session is a connected player state.
    #[must_use]
    pub fn player(&self) -> Option<&PlayerSession> {
        match self {
            Self::Disabled | Self::Unavailable => None,
            Self::Player(player) => Some(player),
        }
    }

    /// Whether the two objects have equal content outside player elapsed time.
    #[must_use]
    pub fn same_content_except_elapsed(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Disabled, Self::Disabled) | (Self::Unavailable, Self::Unavailable) => {
                true
            }
            (Self::Player(left), Self::Player(right)) => {
                left.same_content_except_elapsed(right)
            }
            _ => false,
        }
    }
}

impl Serialize for SessionObject {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match self {
            Self::Player(player) => player.serialize(serializer),
            Self::Disabled | Self::Unavailable => {
                let state = match self {
                    Self::Disabled => "disabled",
                    Self::Unavailable => "unavailable",
                    Self::Player(_) => unreachable!("player handled above"),
                };
                let mut object = serializer.serialize_struct("SessionObject", 1)?;
                object.serialize_field("state", state)?;
                object.end()
            }
        }
    }
}

/// Builds one connected player session from the last raw sample and owners.
///
/// `elapsed` is computed at `now`: playing adds the time since the sample and
/// caps at a positive duration; paused uses the sampled elapsed; stopped is
/// `0.0`. Local MPD URIs join `music_directory`; a remote URL stays as MPD
/// reported it and has no owners.
pub fn build_session(
    sample: &MpdSample,
    music_directory: &Path,
    now: Instant,
    path_owners: &HashMap<PathBuf, Vec<OwnerTarget>>,
) -> Result<SessionObject> {
    let elapsed = session_elapsed(sample, now);
    let mut items = Vec::with_capacity(sample.items.len());

    for item in &sample.items {
        let (path, owners) = if is_remote_url(&item.file) {
            (item.file.clone(), Vec::new())
        } else {
            let local = mpd_file_path(&item.file, music_directory);
            let owners = path_owners.get(&local).cloned().unwrap_or_default();
            let path = local
                .to_str()
                .with_context(|| format!("MPD path is not UTF-8: '{}'", local.display()))?
                .to_string();
            (path, owners)
        };

        items.push(SessionItem {
            id: item.id,
            position: item.position,
            path,
            duration: item.duration,
            tags: item.tags.clone(),
            owners,
        });
    }

    Ok(SessionObject::Player(PlayerSession {
        state: sample.state,
        volume: sample.volume,
        repeat: sample.repeat,
        random: sample.random,
        single: sample.single,
        consume: sample.consume,
        crossfade: sample.crossfade,
        elapsed,
        duration: sample.duration,
        current: sample.current.map(|current| SessionCurrent {
            position: current.position,
            id: current.id,
        }),
        items,
    }))
}

fn session_elapsed(sample: &MpdSample, now: Instant) -> f64 {
    let sampled = sample.elapsed.unwrap_or(0.0);

    match sample.state {
        PlayerState::Stopped => 0.0,
        PlayerState::Paused => sampled,
        PlayerState::Playing => {
            let since = now
                .saturating_duration_since(sample.sampled_at)
                .as_secs_f64();
            let elapsed = sampled + since;
            if let Some(duration) = sample.duration
                && duration > 0.0
            {
                elapsed.min(duration)
            } else {
                elapsed
            }
        }
    }
}

/// Joins one MPD file URI with the configured music directory.
pub(crate) fn mpd_file_path(file: &str, music_directory: &Path) -> PathBuf {
    music_directory.join(file)
}

/// Whether the MPD file value is a remote URL rather than a local path.
pub(crate) fn is_remote_url(file: &str) -> bool {
    let Some(scheme_end) = file.find("://") else {
        return false;
    };
    let scheme = &file[..scheme_end];
    !scheme.is_empty()
        && scheme
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.'))
}
