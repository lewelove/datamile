use serde_json::json;

use crate::actor::MpdEngine;
use crate::commands::MpdCommand;
use crate::config::MpdConfig;

/// Every field has a sane default, and MPD starts disabled.
#[test]
fn mpd_config_defaults_point_at_localhost() {
    let config = MpdConfig::default();

    assert!(!config.enabled);
    assert_eq!(config.host, "127.0.0.1");
    assert_eq!(config.port, 6600);
    assert_eq!(config.music_directory, None);
    assert_eq!(config.addr(), "127.0.0.1:6600");
}

/// Partial declarations keep the defaults for the omitted fields.
#[test]
fn mpd_config_partial_keeps_defaults() {
    let config: MpdConfig = serde_json::from_str(r#"{ "port": 7000 }"#).expect("parse");

    assert_eq!(config.host, "127.0.0.1");
    assert_eq!(config.port, 7000);
    assert!(!config.enabled);
}

/// The block round-trips, including an explicit music directory.
#[test]
fn mpd_config_round_trips() {
    let config = MpdConfig {
        enabled: false,
        host: "mpd.local".to_string(),
        port: 6601,
        music_directory: Some("~/library".to_string()),
    };

    let json = serde_json::to_value(&config).expect("serialize");
    let back: MpdConfig = serde_json::from_value(json).expect("deserialize");

    assert_eq!(config, back);
}

/// Enabled MPD requires an absolute music directory and the error names the key.
#[test]
fn mpd_music_directory_validation_names_the_key() {
    let missing = MpdConfig {
        enabled: true,
        ..MpdConfig::default()
    };
    let error = missing.validate().expect_err("missing directory must fail");
    assert!(error.contains("mpd.music_directory"), "{error}");

    let relative = MpdConfig {
        enabled: true,
        music_directory: Some("../library".to_string()),
        ..MpdConfig::default()
    };
    let error = relative
        .validate()
        .expect_err("relative directory must fail");
    assert!(error.contains("mpd.music_directory"), "{error}");
    assert!(error.contains("../library"), "{error}");

    let absolute = MpdConfig {
        enabled: true,
        music_directory: Some("/music".to_string()),
        ..MpdConfig::default()
    };
    absolute.validate().expect("absolute directory must load");

    let disabled = MpdConfig {
        music_directory: Some("../library".to_string()),
        ..MpdConfig::default()
    };
    disabled
        .validate()
        .expect("disabled MPD ignores the directory rule");
}

/// A detached engine fails each command with the operation name.
#[test]
fn unavailable_engine_errors_name_the_operation() {
    let engine = MpdEngine::unavailable();

    let error = engine
        .execute(MpdCommand::Clear)
        .expect_err("a detached engine has no connection");
    assert!(error.contains("clear"), "{error}");

    let error = engine
        .execute(MpdCommand::Remove { id: 7 })
        .expect_err("a detached engine has no connection");
    assert!(error.contains("remove"), "{error}");
}

/// Each `d.mpd` command names its operation for connection-down errors.
#[test]
fn command_operations_are_stable() {
    let cases = [
        (MpdCommand::Clear, "clear"),
        (MpdCommand::Shuffle, "shuffle"),
        (MpdCommand::Remove { id: 7 }, "remove"),
        (MpdCommand::Move { id: 7, position: 2 }, "move"),
    ];

    for (command, name) in cases {
        assert_eq!(command.operation(), name);
    }
}

/// The `single` mode serialization stays lowercase for the session object.
#[test]
fn single_mode_serializes_lowercase() {
    assert_eq!(
        serde_json::to_value(crate::SingleMode::Disabled).expect("serialize"),
        json!("disabled")
    );
    assert_eq!(
        serde_json::to_value(crate::SingleMode::Oneshot).expect("serialize"),
        json!("oneshot")
    );
}
