//! The client event stream and the request-to-scope rule.

use std::path::PathBuf;

use datamile_media::{UpdateEvent, UpdateScope, UpdateSink};

use super::{StreamSink, UpdateRequest, scope_for_request};

fn added() -> UpdateEvent {
    UpdateEvent::Added {
        media_type: "album".to_string(),
        id: "Artist - A".to_string(),
        dir: PathBuf::from("/music/A"),
    }
}

/// A client stream carries one JSON event per line and ends when its queue is
/// full, so a slow client is unregistered instead of blocking the pass.
#[tokio::test]
async fn stream_sink_unregisters_a_full_queue() {
    let (tx, mut rx) = tokio::sync::mpsc::channel::<String>(1);
    let sink = StreamSink::new(tx);

    sink.event(&added());
    sink.event(&added());
    sink.event(&added());

    assert!(rx.recv().await.is_some(), "the first event fits");
    assert!(rx.recv().await.is_none(), "the stream ends after the drop");
}

/// Each event reaches the client as one JSON object on its own line.
#[tokio::test]
async fn stream_sink_sends_one_json_object_per_event() {
    let (tx, mut rx) = tokio::sync::mpsc::channel::<String>(4);
    let sink = StreamSink::new(tx);

    sink.event(&added());

    let line = rx.recv().await.expect("one line");
    assert!(!line.contains('\n'), "a line must not wrap: {line}");
    let value: serde_json::Value = serde_json::from_str(&line).expect("json object");
    assert_eq!(value["event"], serde_json::json!("added"));
    assert_eq!(value["id"], serde_json::json!("Artist - A"));
}

/// Explicit entity keys win over the path, so forcing one entity never
/// recompiles its sibling media types in the same directory.
#[test]
fn request_entities_take_precedence_over_path_and_media_type() {
    let request = UpdateRequest {
        path: Some("/media/A".to_string()),
        media_type: Some("movie".to_string()),
        entities: vec![datamile_lock::EntityKey {
            media_type: "album".to_string(),
            dir: PathBuf::from("/media/A"),
        }],
        force: true,
        jobs: None,
    };

    let expected = datamile_lock::EntityKey {
        media_type: "album".to_string(),
        dir: PathBuf::from("/media/A"),
    };

    assert_eq!(
        scope_for_request(&request),
        UpdateScope::Entities(std::collections::BTreeSet::from([expected]))
    );
}
