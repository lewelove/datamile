//! The update stream the daemon sends: one JSON event per line, and the
//! `Finished` line that gives the command its exit status.

use datamile_media::{PassResult, StreamSink, UpdateEvent, UpdateSink};

use super::parse_event;

fn finished(failed: usize) -> UpdateEvent {
    UpdateEvent::Finished {
        discovered: 2,
        added: 1,
        updated: 1,
        unchanged: 0,
        removed: 0,
        failed,
    }
}

/// A serialized `Finished` is what gives the CLI its exit status.
#[test]
fn finished_event_round_trips_through_the_stream() {
    let (tx, mut rx) = tokio::sync::mpsc::channel::<String>(4);
    let sink = StreamSink::new(tx);

    sink.event(&finished(2));

    let line = rx.try_recv().expect("line");
    let recorder = datamile_media::update::CompositeSink::new(Vec::new());
    let result = parse_event(&line, &recorder).expect("Finished");

    assert_eq!(
        result,
        PassResult {
            discovered: 2,
            added: 1,
            updated: 1,
            unchanged: 0,
            removed: 0,
            failed: 2,
        }
    );
    assert!(!result.ok(), "any failure makes the command non-zero");
}
