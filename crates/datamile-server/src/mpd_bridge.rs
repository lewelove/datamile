use std::sync::Arc;

use datamile_logic::OwnerTarget;
use datamile_mpd::{RawMpdStatus, RawQueueSong};
use tokio::sync::broadcast;

use crate::state::ServerState;

pub(crate) fn queue_item(
    song: &RawQueueSong,
    owners: &[OwnerTarget],
) -> serde_json::Value {
    serde_json::json!({
        "id": song.id,
        "file": song.file,
        "title": song.title,
        "artist": song.artist,
        "owners": owners,
    })
}

/// Adds the owner Targets to a raw MPD snapshot and publishes it on `/ws`.
async fn publish(raw: &RawMpdStatus, state: &ServerState) -> anyhow::Result<()> {
    let files: Vec<&str> = std::iter::once(raw.file.as_str())
        .chain(raw.queue.iter().map(|song| song.file.as_str()))
        .collect();
    let mut owners = state.owners_for_uris(&files).await?.into_iter();

    // The playing file is the first entry, so it always has an owners list.
    let current_owners = owners
        .next()
        .expect("the playing file comes before the queue");
    let queue: Vec<serde_json::Value> = raw
        .queue
        .iter()
        .zip(owners)
        .map(|(song, owners)| queue_item(song, &owners))
        .collect();

    let payload = serde_json::json!({
        "type": "MPD_STATUS",
        "state": raw.state,
        "owners": current_owners,
        "file": raw.file,
        "elapsed": raw.elapsed,
        "duration": raw.duration,
        "title": raw.title,
        "artist": raw.artist,
        "queue": queue
    });

    state.set_playing_file(raw.file.clone()).await;
    state.broadcast(&payload);

    Ok(())
}

pub(crate) fn start_status_bridge(
    status_tx: &broadcast::Sender<RawMpdStatus>,
    state: Arc<ServerState>,
) {
    let mut rx = status_tx.subscribe();

    tokio::spawn(async move {
        loop {
            tokio::select! {
                () = state.shutdown.wait() => break,
                raw = rx.recv() => {
                    let Ok(raw) = raw else {
                        break;
                    };
                    if let Err(error) = publish(&raw, &state).await {
                        log::error!("MPD status bridge failed: {error:#}");
                    }
                }
            }
        }
    });
}
