//! The shared Update event log levels, tested in their own process so the
//! capture logger is the one process logger.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use datamile_domain::{UpdateEvent, log_event};

struct CaptureLogger(Arc<Mutex<Vec<(log::Level, String)>>>);

impl log::Log for CaptureLogger {
    fn enabled(&self, _metadata: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        self.0
            .lock()
            .expect("log records")
            .push((record.level(), record.args().to_string()));
    }

    fn flush(&self) {}
}

/// `log_event` uses error for failures, debug for unchanged roots, and info
/// for every other event.
///
/// The failure this catches is a level map that hides failures or makes clean
/// roots appear at the default info filter.
#[test]
fn log_event_maps_each_event_to_its_level() {
    let records = Arc::new(Mutex::new(Vec::new()));
    log::set_boxed_logger(Box::new(CaptureLogger(Arc::clone(&records))))
        .expect("the test installs the one process logger");
    log::set_max_level(log::LevelFilter::Trace);

    let events = [
        UpdateEvent::Started {
            discovered: 1,
            dirty: 1,
        },
        UpdateEvent::Added {
            media_type: "album".to_string(),
            id: "Artist - A".to_string(),
            dir: PathBuf::from("/music/A"),
        },
        UpdateEvent::Updated {
            media_type: "album".to_string(),
            id: "Artist - A".to_string(),
            dir: PathBuf::from("/music/A"),
        },
        UpdateEvent::Unchanged {
            media_type: "album".to_string(),
            id: "Artist - A".to_string(),
            dir: PathBuf::from("/music/A"),
        },
        UpdateEvent::Removed {
            media_type: "album".to_string(),
            dir: PathBuf::from("/music/A"),
        },
        UpdateEvent::Failed {
            media_type: "album".to_string(),
            dir: None,
            error: "bad".to_string(),
        },
        UpdateEvent::Finished {
            discovered: 1,
            added: 0,
            updated: 0,
            unchanged: 0,
            removed: 0,
            failed: 0,
        },
    ];
    for event in &events {
        log_event(event);
    }

    let captured = records.lock().expect("log records");
    let levels: Vec<log::Level> = captured.iter().map(|(level, _)| *level).collect();
    assert_eq!(
        levels,
        vec![
            log::Level::Info,
            log::Level::Info,
            log::Level::Info,
            log::Level::Debug,
            log::Level::Info,
            log::Level::Error,
            log::Level::Info,
        ]
    );
    let texts: Vec<&str> = captured.iter().map(|(_, text)| text.as_str()).collect();
    let expected: Vec<String> = events.iter().map(ToString::to_string).collect();
    assert_eq!(
        texts,
        expected.iter().map(String::as_str).collect::<Vec<_>>()
    );
}
