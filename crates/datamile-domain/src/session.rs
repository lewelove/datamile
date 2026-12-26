use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Result, anyhow};
use datamile_logic::OwnerTarget;
use datamile_mpd::{MpdSample, PlayerState, SingleMode};
use serde::ser::SerializeStruct;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// One queue item in the session object sent to clients and `d.mpd.session()`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionItem {
    pub id: u64,
    pub position: usize,
    pub path: String,
    pub duration: Option<f64>,
    pub tags: std::collections::BTreeMap<String, Vec<String>>,
    pub owners: Vec<OwnerTarget>,
}

/// The current queue item pointer in the session object.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionCurrent {
    pub position: usize,
    pub id: u64,
}

/// The connected player fields of one session object.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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

#[derive(Deserialize)]
struct LifecycleSession {
    state: LifecycleState,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SessionObjectWire {
    Player(PlayerSession),
    Lifecycle(LifecycleSession),
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum LifecycleState {
    Disabled,
    Unavailable,
}

impl<'de> Deserialize<'de> for SessionObject {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        match SessionObjectWire::deserialize(deserializer)? {
            SessionObjectWire::Player(player) => Ok(Self::Player(player)),
            SessionObjectWire::Lifecycle(LifecycleSession {
                state: LifecycleState::Disabled,
            }) => Ok(Self::Disabled),
            SessionObjectWire::Lifecycle(LifecycleSession {
                state: LifecycleState::Unavailable,
            }) => Ok(Self::Unavailable),
        }
    }
}

/// The current MPD service view one session build uses.
pub enum SessionView {
    Off,
    On {
        base: PathBuf,
        sample: Option<MpdSample>,
    },
}

/// Builds the session object for one service view and owner lookup.
///
/// `Off` builds the disabled object, `On` with no sample builds the
/// unavailable object, and `On` with a sample builds the player projection.
/// The owner lookup is keyed by canonical local path and each owner list is
/// sorted by Target identity.
pub fn build_session(
    view: &SessionView,
    path_owners: &HashMap<PathBuf, Vec<OwnerTarget>>,
    now: Instant,
) -> Result<SessionObject> {
    match view {
        SessionView::Off => Ok(SessionObject::Disabled),
        SessionView::On { sample: None, .. } => Ok(SessionObject::Unavailable),
        SessionView::On {
            base,
            sample: Some(sample),
        } => build_player_session(sample, base, now, path_owners),
    }
}

fn build_player_session(
    sample: &MpdSample,
    base: &Path,
    now: Instant,
    path_owners: &HashMap<PathBuf, Vec<OwnerTarget>>,
) -> Result<SessionObject> {
    let elapsed = session_elapsed(sample, now);
    let mut items = Vec::with_capacity(sample.items.len());

    for item in &sample.items {
        let (path, owners) = read_item_path(&item.file, base, path_owners)?;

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

fn read_item_path(
    file: &str,
    base: &Path,
    path_owners: &HashMap<PathBuf, Vec<OwnerTarget>>,
) -> Result<(String, Vec<OwnerTarget>)> {
    if is_remote_url(file) {
        return Ok((file.to_string(), Vec::new()));
    }

    let raw = Path::new(file);
    let candidate = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        base.join(raw)
    };
    let normalized = lexical_normalize(&candidate);
    if !normalized.starts_with(base) {
        return Ok((path_string(&normalized)?, Vec::new()));
    }

    match normalized.canonicalize() {
        Ok(canonical) => {
            let path = path_string(&canonical)?;
            let owners = if canonical.starts_with(base) {
                sorted_owners(path_owners.get(&canonical))
            } else {
                Vec::new()
            };
            Ok((path, owners))
        }
        Err(error) => {
            log::debug!(
                "Cannot canonicalize MPD item path {}: {error}",
                normalized.display()
            );
            Ok((path_string(&normalized)?, Vec::new()))
        }
    }
}

fn sorted_owners(owners: Option<&Vec<OwnerTarget>>) -> Vec<OwnerTarget> {
    let mut owners = owners.cloned().unwrap_or_default();
    owners.sort_by(|left, right| {
        left.media
            .cmp(&right.media)
            .then_with(|| left.id.cmp(&right.id))
            .then_with(|| left.steps.cmp(&right.steps))
    });
    owners
}

fn path_string(path: &Path) -> Result<String> {
    path.to_str()
        .map(str::to_string)
        .ok_or_else(|| anyhow!("MPD path is not valid UTF-8: '{}'", path.display()))
}

fn lexical_normalize(path: &Path) -> PathBuf {
    use std::path::Component;

    let mut normalized = PathBuf::new();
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
