use anyhow::{Context, Result};
pub use libactions::discogs::{TargetUrl, parse_discogs_url};
use libactions::discogs::{
    fetch_discogs_master, fetch_discogs_release, format_artist_credits,
    parse_discogs_position,
};

use crate::models::{AlbumData, Track};

pub async fn execute_discogs(target: TargetUrl, data: &mut AlbumData) -> Result<()> {
    match target {
        TargetUrl::DiscogsMaster(id) => {
            fetch_and_fill_discogs_master(id, data).await?;
        }
        TargetUrl::DiscogsRelease(id) => {
            let release = fetch_discogs_release(id).await?;
            if let Some(master_id) = release.master_id {
                fetch_and_fill_discogs_master(master_id, data).await?;
            } else {
                fill_from_discogs_release(release, data)?;
            }
        }
    }
    Ok(())
}

async fn fetch_and_fill_discogs_master(id: u64, data: &mut AlbumData) -> Result<()> {
    let master = fetch_discogs_master(id).await?;

    fill_discogs_album(
        data,
        master.title,
        master
            .year
            .map_or_else(String::new, |year| year.to_string()),
        master.artists,
        master.tracklist,
    )
}

fn fill_from_discogs_release(
    release: discogs_rs::Release,
    data: &mut AlbumData,
) -> Result<()> {
    fill_discogs_album(
        data,
        release.title,
        release
            .year
            .map_or_else(String::new, |year| year.to_string()),
        release.artists,
        release.tracklist,
    )
}

fn fill_discogs_album(
    data: &mut AlbumData,
    title: String,
    album_date: String,
    artists: Option<Vec<discogs_rs::ArtistCredit>>,
    tracklist: Option<Vec<discogs_rs::Track>>,
) -> Result<()> {
    data.album = title;
    data.date = album_date;

    if let Some(artists) = artists {
        data.albumartist = format_artist_credits(&artists);
    }

    let mut tracks = Vec::new();
    if let Some(tracklist) = tracklist {
        let mut disc_counter = 1;
        let mut track_counter = 0;
        for track in tracklist {
            if let Some(position) = track.position {
                if position.is_empty() {
                    continue;
                }
                let (disc, number) = parse_discogs_position(
                    &position,
                    &mut disc_counter,
                    &mut track_counter,
                );
                let track_artist = parse_track_artist(&track.extra)?;
                tracks.push(Track {
                    discnumber: disc,
                    tracknumber: number,
                    title: track.title,
                    artist: track_artist,
                });
            }
        }
    }
    data.tracks = tracks;

    Ok(())
}

fn parse_track_artist(extra: &discogs_rs::ExtraFields) -> Result<Option<String>> {
    let Some(artists_val) = extra.get("artists") else {
        return Ok(None);
    };
    let artists: Vec<discogs_rs::ArtistCredit> =
        serde_json::from_value(artists_val.clone())
            .context("Failed to parse Discogs track artists")?;
    let parsed = format_artist_credits(&artists);

    Ok((!parsed.is_empty()).then_some(parsed))
}

#[cfg(test)]
mod tests;
