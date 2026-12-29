//! The control stream adapter over the one pass callback.

use std::path::PathBuf;

use datamile_domain::UpdateEvent;
use tokio::sync::mpsc::unbounded_channel;

use super::PassConsumer;

fn added() -> UpdateEvent {
    UpdateEvent::Added {
        media_type: "album".to_string(),
        id: "Artist - A".to_string(),
        dir: PathBuf::from("/music/A"),
    }
}

/// One event reaches a control client as one JSON object without a newline.
///
/// The failure this catches is a stream that serializes its own shape or loses
/// the event before delivery.
#[tokio::test]
async fn control_consumer_sends_one_json_line_per_event() {
    let (tx, mut rx) = unbounded_channel::<String>();
    let consumer = PassConsumer::control(tx);

    consumer.event(&added());

    let line = rx.recv().await.expect("one line");
    assert!(!line.contains('\n'), "a line must not wrap: {line}");
    let value: serde_json::Value = serde_json::from_str(&line).expect("json object");
    assert_eq!(value["event"], serde_json::json!("added"));
    assert_eq!(value["id"], serde_json::json!("Artist - A"));
}

/// Every event reaches a live control reader in order, even when the pass
/// emits more events than a small bounded queue would hold.
///
/// The failure this catches is a full queue that drops events and closes the
/// stream before `Finished`.
#[tokio::test]
async fn control_consumer_sends_every_event_without_dropping() {
    let (tx, mut rx) = unbounded_channel::<String>();
    let consumer = PassConsumer::control(tx);

    for _ in 0..1000 {
        consumer.event(&added());
    }
    drop(consumer);

    let mut count = 0;
    while rx.recv().await.is_some() {
        count += 1;
    }
    assert_eq!(count, 1000);
}
