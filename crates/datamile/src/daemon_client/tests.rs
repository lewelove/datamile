//! The update stream the daemon sends: one JSON event per line, and the
//! `Finished` line that gives the command its exit status.

use std::sync::Mutex;

use datamile_domain::{PassResult, UpdateEvent, UpdateSink};

use super::parse_event;

/// A sink that records every event, so the test can read what the stream sent.
#[derive(Default)]
struct Recorder {
    events: Mutex<Vec<UpdateEvent>>,
}

impl UpdateSink for Recorder {
    fn event(&self, event: &UpdateEvent) {
        self.events.lock().expect("lock").push(event.clone());
    }
}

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
    let line = serde_json::to_string(&finished(2)).expect("line");
    let recorder = Recorder::default();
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
