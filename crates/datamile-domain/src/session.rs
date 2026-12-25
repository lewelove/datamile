use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result};
use datamile_logic::OwnerTarget;
use datamile_mpd::{MpdSample, PlayerState, SingleMode};
use serde::Serialize;

/// One queue item in the session object sent to clients and `d.mpd.state()`.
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

/// The complete MPD session object carried by `SESSIONS` and `d.mpd.state()`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SessionObject {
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

impl SessionObject {
    /// A stopped, empty session used before MPD reports its first sample.
    #[must_use]
    pub fn empty() -> Self {
        Self {
            state: PlayerState::Stopped,
            volume: 0,
            repeat: false,
            random: false,
            single: SingleMode::Disabled,
            consume: false,
            crossfade: 0.0,
            elapsed: 0.0,
            duration: None,
            current: None,
            items: Vec::new(),
        }
    }

    /// Whether every queue item has the same `owners` list in both sessions.
    ///
    /// Only each item's `owners` list, in queue order, and the item count take
    /// part in the comparison.
    #[must_use]
    pub fn same_item_owners(&self, other: &Self) -> bool {
        self.items.len() == other.items.len()
            && self
                .items
                .iter()
                .zip(&other.items)
                .all(|(left, right)| left.owners == right.owners)
    }
}

/// Builds one session object from the last raw sample and current owners.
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

    Ok(SessionObject {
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
    })
}

fn session_elapsed(sample: &MpdSample, now: Instant) -> f64 {
    let sampled = sample.elapsed.unwrap_or(0.0);

    match sample.state {
        PlayerState::Stopped => 0.0,
        PlayerState::Paused => sampled,
        PlayerState::Playing => {
            let mut elapsed = sampled
                + now
                    .saturating_duration_since(sample.sampled_at)
                    .as_secs_f64();
            if let Some(duration) = sample.duration
                && duration > 0.0
                && elapsed > duration
            {
                elapsed = duration;
            }
            elapsed
        }
    }
}

/// Whether an MPD `file` value is a remote URL rather than a local path.
#[must_use]
pub(crate) fn is_remote_url(file: &str) -> bool {
    let Some((scheme, _)) = file.split_once("://") else {
        return false;
    };
    let mut chars = scheme.chars();
    let Some(first) = chars.next() else {
        return false;
    };

    first.is_ascii_alphabetic()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// Joins an MPD `file` value with the configured music directory.
fn mpd_file_path(file: &str, music_directory: &Path) -> PathBuf {
    let path = Path::new(file);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        music_directory.join(path)
    }
}
