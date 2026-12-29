use anyhow::Result;
use libactions::musicbrainz::{MusicBrainzClient, MusicBrainzTarget};
use serde_json::Value;

use crate::models::{AlbumData, Track};

/// The collect program makes one `MusicBrainz` request per call.
const RETRY_BUDGET: usize = 0;

pub async fn execute_musicbrainz(
    target: MusicBrainzTarget,
    data: &mut AlbumData,
) -> Result<()> {
    let client = MusicBrainzClient::new()?;

    match target {
        MusicBrainzTarget::Release(release_mbid) => {
            fetch_and_fill_release(&client, &release_mbid, data).await?;
        }
        MusicBrainzTarget::ReleaseGroup(rg_mbid) => {
            fetch_and_fill_release_group(&client, &rg_mbid, data).await?;
        }
    }

    Ok(())
}

async fn fetch_and_fill_release(
    client: &MusicBrainzClient,
    release_mbid: &str,
    data: &mut AlbumData,
) -> Result<()> {
    let release_val = client.fetch_release(release_mbid, RETRY_BUDGET).await?;

    fill_from_mb_release(&release_val, data);

    if data.date.is_empty()
        && let Some(rg_id) = release_val
            .get("release-group")
            .and_then(|rg| rg.get("id"))
            .and_then(Value::as_str)
        && let Ok(rg_val) = client.fetch_release_group(rg_id, RETRY_BUDGET).await
        && let Some(first_date) = rg_val.get("first-release-date").and_then(Value::as_str)
    {
        data.date = first_date.to_string();
    }

    Ok(())
}

async fn fetch_and_fill_release_group(
    client: &MusicBrainzClient,
    rg_mbid: &str,
    data: &mut AlbumData,
) -> Result<()> {
    let rg_val = client.fetch_release_group(rg_mbid, RETRY_BUDGET).await?;

    data.album = rg_val
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    data.albumartist = format_mb_artist_credits(rg_val.get("artist-credit"));
    data.date = rg_val
        .get("first-release-date")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    let all_releases = client.browse_all_releases(rg_mbid, RETRY_BUDGET).await?;

    if let Some(releases_arr) = all_releases.as_array()
        && let Some(best_release) = select_best_release(releases_arr)
    {
        data.tracks =
            extract_tracks_from_media(best_release.get("media"), &data.albumartist);
        if data.date.is_empty()
            && let Some(d) = best_release.get("date").and_then(Value::as_str)
        {
            data.date = d.to_string();
        }
    }

    Ok(())
}

fn select_best_release(releases: &[Value]) -> Option<&Value> {
    let with_tracks: Vec<&Value> = releases
        .iter()
        .filter(|r| {
            r.get("media").and_then(Value::as_array).is_some_and(|m| {
                m.iter().any(|medium| {
                    medium
                        .get("tracks")
                        .and_then(Value::as_array)
                        .is_some_and(|t| !t.is_empty())
                })
            })
        })
        .collect();

    with_tracks
        .iter()
        .copied()
        .find(|r| r.get("status").and_then(Value::as_str) == Some("Official"))
        .or_else(|| with_tracks.into_iter().next())
        .or_else(|| releases.first())
}

fn fill_from_mb_release(release_val: &Value, data: &mut AlbumData) {
    data.album = release_val
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    data.albumartist = format_mb_artist_credits(release_val.get("artist-credit"));

    data.date = release_val
        .get("date")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    data.tracks = extract_tracks_from_media(release_val.get("media"), &data.albumartist);
}

fn extract_tracks_from_media(media_val: Option<&Value>, albumartist: &str) -> Vec<Track> {
    let mut tracks = Vec::new();
    let Some(media_arr) = media_val.and_then(Value::as_array) else {
        return tracks;
    };

    for (disc_idx, medium) in media_arr.iter().enumerate() {
        let fallback_disc = u32::try_from(disc_idx.saturating_add(1)).unwrap_or(u32::MAX);
        let disc_no = medium
            .get("position")
            .and_then(Value::as_u64)
            .and_then(|p| u32::try_from(p).ok())
            .unwrap_or(fallback_disc);

        let Some(track_arr) = medium.get("tracks").and_then(Value::as_array) else {
            continue;
        };

        for (track_idx, track) in track_arr.iter().enumerate() {
            let fallback_track =
                u32::try_from(track_idx.saturating_add(1)).unwrap_or(u32::MAX);
            let track_no = track
                .get("position")
                .and_then(Value::as_u64)
                .and_then(|p| u32::try_from(p).ok())
                .unwrap_or(fallback_track);

            let title = track
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();

            let artist_credit = format_mb_artist_credits(track.get("artist-credit"));
            let track_artist =
                if !artist_credit.is_empty() && artist_credit != albumartist {
                    Some(artist_credit)
                } else {
                    None
                };

            tracks.push(Track {
                discnumber: disc_no,
                tracknumber: track_no,
                title,
                artist: track_artist,
            });
        }
    }

    tracks
}

#[must_use]
pub fn format_mb_artist_credits(val: Option<&Value>) -> String {
    let Some(arr) = val.and_then(Value::as_array) else {
        return String::new();
    };

    let mut out = String::new();
    for item in arr {
        let name = item
            .get("name")
            .or_else(|| item.get("artist").and_then(|a| a.get("name")))
            .and_then(Value::as_str)
            .unwrap_or("");
        let join = item.get("joinphrase").and_then(Value::as_str).unwrap_or("");
        out.push_str(name);
        out.push_str(join);
    }
    out.trim().to_string()
}
