use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use mpd_client::Client;
use mpd_client::commands::{Queue, Status};
use mpd_client::responses::{PlayState, Song, SongInQueue};
use mpd_client::tag::Tag;

use crate::commands::SingleMode;

/// The player state carried by a session object.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlayerState {
    Playing,
    Paused,
    Stopped,
}

/// One queue item id and position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MpdCurrent {
    pub position: usize,
    pub id: u64,
}

/// One raw queue item from MPD.
#[derive(Clone, Debug, PartialEq)]
pub struct MpdItem {
    pub id: u64,
    pub position: usize,
    pub file: String,
    pub duration: Option<f64>,
    pub tags: std::collections::BTreeMap<String, Vec<String>>,
}

/// One raw MPD sample: `(Status, Queue)` plus the monotonic arrival time.
#[derive(Clone, Debug)]
pub struct MpdSample {
    pub state: PlayerState,
    pub volume: u8,
    pub repeat: bool,
    pub random: bool,
    pub single: SingleMode,
    pub consume: bool,
    pub crossfade: f64,
    pub elapsed: Option<f64>,
    pub duration: Option<f64>,
    pub current: Option<MpdCurrent>,
    pub items: Vec<MpdItem>,
    pub sampled_at: Instant,
}

/// Reads one sample from `client` with one `(Status, Queue)` command list.
///
/// No `CurrentSong` command is sent: `Status.current_song` names the current
/// queue item by position and id.
pub(crate) async fn take_sample(client: &Client) -> Result<MpdSample> {
    let (status, queue): (mpd_client::responses::Status, Vec<SongInQueue>) = client
        .command_list((Status, Queue))
        .await
        .context("MPD sample command list failed")?;

    Ok(sample_from_parts(&status, queue, Instant::now()))
}

fn sample_from_parts(
    status: &mpd_client::responses::Status,
    queue: Vec<SongInQueue>,
    sampled_at: Instant,
) -> MpdSample {
    let state = match status.state {
        PlayState::Playing => PlayerState::Playing,
        PlayState::Paused => PlayerState::Paused,
        PlayState::Stopped => PlayerState::Stopped,
    };
    let single = match status.single {
        mpd_client::commands::SingleMode::Disabled => SingleMode::Disabled,
        mpd_client::commands::SingleMode::Enabled => SingleMode::Enabled,
        mpd_client::commands::SingleMode::Oneshot => SingleMode::Oneshot,
    };
    let current = status.current_song.map(|(position, id)| MpdCurrent {
        position: position.0,
        id: id.0,
    });
    let items = queue.into_iter().map(item_from_song).collect();

    MpdSample {
        state,
        volume: status.volume,
        repeat: status.repeat,
        random: status.random,
        single,
        consume: status.consume,
        crossfade: status.crossfade.as_secs_f64(),
        elapsed: status.elapsed.map(duration_seconds),
        duration: status.duration.map(duration_seconds),
        current,
        items,
        sampled_at,
    }
}

fn duration_seconds(duration: Duration) -> f64 {
    duration.as_secs_f64()
}

fn item_from_song(item: SongInQueue) -> MpdItem {
    let Song {
        url,
        duration,
        tags,
        ..
    } = item.song;
    let tags = tags
        .into_iter()
        .map(|(tag, values)| (tag_name(&tag), values))
        .collect();

    MpdItem {
        id: item.id.0,
        position: item.position.0,
        file: url,
        duration: duration.map(duration_seconds),
        tags,
    }
}

/// The protocol name of one tag, including tags `mpd_client` does not know.
fn tag_name(tag: &Tag) -> String {
    match tag {
        Tag::Album => "Album".to_string(),
        Tag::AlbumArtist => "AlbumArtist".to_string(),
        Tag::AlbumArtistSort => "AlbumArtistSort".to_string(),
        Tag::AlbumSort => "AlbumSort".to_string(),
        Tag::Artist => "Artist".to_string(),
        Tag::ArtistSort => "ArtistSort".to_string(),
        Tag::Comment => "Comment".to_string(),
        Tag::Composer => "Composer".to_string(),
        Tag::ComposerSort => "ComposerSort".to_string(),
        Tag::Conductor => "Conductor".to_string(),
        Tag::Date => "Date".to_string(),
        Tag::Disc => "Disc".to_string(),
        Tag::Ensemble => "Ensemble".to_string(),
        Tag::Genre => "Genre".to_string(),
        Tag::Grouping => "Grouping".to_string(),
        Tag::Label => "Label".to_string(),
        Tag::Location => "Location".to_string(),
        Tag::Movement => "Movement".to_string(),
        Tag::MovementNumber => "MovementNumber".to_string(),
        Tag::MusicBrainzArtistId => "MUSICBRAINZ_ARTISTID".to_string(),
        Tag::MusicBrainzRecordingId => "MUSICBRAINZ_TRACKID".to_string(),
        Tag::MusicBrainzReleaseArtistId => "MUSICBRAINZ_ALBUMARTISTID".to_string(),
        Tag::MusicBrainzReleaseId => "MUSICBRAINZ_ALBUMID".to_string(),
        Tag::MusicBrainzTrackId => "MUSICBRAINZ_RELEASETRACKID".to_string(),
        Tag::MusicBrainzWorkId => "MUSICBRAINZ_WORKID".to_string(),
        Tag::Name => "Name".to_string(),
        Tag::OriginalDate => "OriginalDate".to_string(),
        Tag::Performer => "Performer".to_string(),
        Tag::Title => "Title".to_string(),
        Tag::Track => "Track".to_string(),
        Tag::Work => "Work".to_string(),
        Tag::Other(raw) => raw.to_string(),
        other => unreachable!("mpd_client added an unhandled tag: {other:?}"),
    }
}
