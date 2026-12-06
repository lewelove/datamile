use std::sync::Arc;

use datamile_logic::PlayableLookupItem;
use datamile_mpd::{RawMpdStatus, RawQueueSong};
use tokio::sync::broadcast;

use crate::state::ServerState;

/// The media type MPD reports while `datamile-mpv` has not replaced the bridge.
const MPD_MEDIA_TYPE: &str = "album";

/// The bridge only understands albums, so a file playable under several media
/// types resolves to its album owner.
pub(crate) fn album_owner(owners: &[PlayableLookupItem]) -> Option<&PlayableLookupItem> {
    owners.iter().find(|item| item.media_type == MPD_MEDIA_TYPE)
}

pub(crate) fn queue_item(
    song: &RawQueueSong,
    item: Option<&PlayableLookupItem>,
) -> serde_json::Value {
    let Some(item) = item else {
        return serde_json::json!({
            "id": song.id,
            "file": song.file,
            "title": song.title,
            "artist": song.artist,
            "media_type": serde_json::Value::Null,
            "media_id": serde_json::Value::Null,
            "node_index": serde_json::Value::Null,
            "track_no": serde_json::Value::Null,
            "disc_no": 1,
            "duration": "",
            "duration_ms": 0,
        });
    };

    let meta = &item.meta;
    serde_json::json!({
        "id": song.id,
        "file": song.file,
        "title": song.title.clone().or_else(|| meta.title.clone()),
        "artist": song.artist.clone().or_else(|| meta.artist.clone()),
        "media_type": item.media_type,
        "media_id": item.media_id,
        "node_index": item.node_index,
        "track_no": meta.track_no,
        "disc_no": meta.disc_no,
        "duration": meta.duration,
        "duration_ms": meta.duration_ms,
    })
}

/// Adds Datamile identifiers to a raw MPD snapshot and publishes it on `/ws`.
async fn publish(raw: &RawMpdStatus, state: &ServerState) {
    let files: Vec<&str> = std::iter::once(raw.file.as_str())
        .chain(raw.queue.iter().map(|song| song.file.as_str()))
        .collect();
    let mut owners = state.playable_owners(&files).await.into_iter();

    // The playing file is the first entry, so it always has an owners list.
    let current_owners = owners
        .next()
        .expect("the playing file comes before the queue");
    let current = album_owner(&current_owners);
    let queue: Vec<serde_json::Value> = raw
        .queue
        .iter()
        .zip(owners)
        .map(|(song, owners)| queue_item(song, album_owner(&owners)))
        .collect();

    let media_type = current.map(|m| m.media_type.clone());
    let media_id = current.map(|m| m.media_id.clone());
    let node_index = current.map(|m| m.node_index);

    let payload = serde_json::json!({
        "type": "MPD_STATUS",
        "state": raw.state,
        "media_type": media_type,
        "media_id": media_id,
        "node_index": node_index,
        "file": raw.file,
        "elapsed": raw.elapsed,
        "duration": raw.duration,
        "title": raw.title,
        "artist": raw.artist,
        "queue": queue
    });

    state.set_playing_file(raw.file.clone()).await;
    state.broadcast(&payload);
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
                    publish(&raw, &state).await;
                }
            }
        }
    });
}
