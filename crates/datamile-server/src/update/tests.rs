//! The client event stream and the request-to-scope rule.

use std::path::PathBuf;

use datamile_domain::{UpdateEvent, UpdateScope, UpdateSink};

use super::{PendingUpdate, StreamSink, UpdateQueue, UpdateRequest, scope_for_request};

fn added() -> UpdateEvent {
    UpdateEvent::Added {
        media_type: "album".to_string(),
        id: "Artist - A".to_string(),
        dir: PathBuf::from("/music/A"),
    }
}

fn pending() -> PendingUpdate {
    PendingUpdate {
        scope: UpdateScope::All { media_type: None },
        force: false,
        jobs: None,
        event_txs: Vec::new(),
    }
}

/// A request that arrives during a pass waits, and `finish` hands it back so
/// the caller runs it next instead of dropping it.
///
/// The failure this catches is a queue that forgets the waiter, which loses an
/// update the client already asked for.
#[test]
fn update_queue_hands_back_the_request_that_waited() {
    let queue = UpdateQueue::default();

    assert!(
        queue.begin(pending()).expect("lock").is_some(),
        "the first request runs"
    );
    assert!(
        queue.begin(pending()).expect("lock").is_none(),
        "the second request waits"
    );

    assert!(
        queue.finish().expect("lock").is_some(),
        "the queued request runs next"
    );
    assert!(queue.finish().expect("lock").is_none(), "the queue is idle");
}

/// A failed pass marks the queue idle and still returns the waiter, so the
/// next request is not stuck behind a pass that already died.
///
/// The failure this catches is a queue left marked as running, which makes
/// every later update wait forever.
#[test]
fn update_queue_fail_drains_the_waiter_and_stays_idle() {
    let queue = UpdateQueue::default();

    assert!(queue.begin(pending()).expect("lock").is_some());
    assert!(queue.begin(pending()).expect("lock").is_none());

    assert!(
        queue.fail().expect("lock").is_some(),
        "the failed pass returns the waiter"
    );
    assert!(
        queue.begin(pending()).expect("lock").is_some(),
        "the queue accepts a new pass"
    );
    assert!(queue.fail().expect("lock").is_none(), "nothing waited");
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
