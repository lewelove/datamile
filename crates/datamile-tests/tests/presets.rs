//! Presets on the wire: the init snapshot carries the nested `presets` map
//! verbatim, and a reload replaces it.

use anyhow::Result;
use datamile_tests::{TestEnv, TestServer, TestSocket};
use serde_json::{Value, json};

const PRESETS: &str = r#"
datamile.preset({ "action", "open_folder" }, {
    label = "Open folder",
    description = "Open the entity folder",
    action = "open_folder",
})
datamile.preset({ "shelf", "ambient" }, {
    label = "Ambient",
    description = "Quiet albums",
    predicate = { filter = "owned" },
    sequence = { order = "alpha" },
    split = { { facet = "genre" } },
    presets = { { "action", "open_folder" } },
})
datamile.preset({ "cabinet", "music" }, {
    label = "Music",
    presets = { { "shelf", "ambient" } },
})
"#;

const NEXT_PRESETS: &str = r#"
datamile.preset({ "shelf", "next" }, {
    label = "Next",
    predicate = false,
    sequence = { order = "alpha", reverse = true },
})
"#;

/// INIT carries the snapshot fields and the nested Preset map verbatim, and a
/// reload publishes `CONFIG_UPDATE` so a client refetches the new snapshot.
/// This catches resolved Preset defaults or a stale Preset map.
#[tokio::test]
async fn snapshot_presets_wire_and_reload() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let base = std::fs::read_to_string(env.config_path())?;
    env.write_config(&format!("{base}{PRESETS}"))?;

    let mut server = TestServer::start(&env).await?;
    let mut socket = TestSocket::connect(&server).await?;

    let init: Value = serde_json::from_str(&socket.next_text().await?)?;
    assert_eq!(init["type"], json!("INIT"));
    let sessions: Value = serde_json::from_str(&socket.next_text().await?)?;
    assert_eq!(sessions["type"], json!("SESSIONS"));
    assert_eq!(init["media"], json!(["album"]));
    assert_eq!(init["filters"], json!(["owned"]));
    assert_eq!(init["orders"], json!(["alpha"]));
    assert_eq!(init["facets"], json!({ "genre": ["Rock"] }));
    assert_eq!(
        init["presets"]["action"]["open_folder"],
        json!({
            "label": "Open folder",
            "description": "Open the entity folder",
            "action": "open_folder"
        })
    );
    assert_eq!(
        init["presets"]["shelf"]["ambient"],
        json!({
            "label": "Ambient",
            "description": "Quiet albums",
            "predicate": { "filter": "owned" },
            "sequence": { "order": "alpha" },
            "split": [{ "facet": "genre" }],
            "presets": [["action", "open_folder"]]
        })
    );
    assert_eq!(
        init["presets"]["cabinet"]["music"],
        json!({
            "label": "Music",
            "presets": [["shelf", "ambient"]]
        })
    );
    let roles: Vec<&str> = init["presets"]
        .as_object()
        .expect("presets object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(roles, ["action", "cabinet", "shelf"]);
    assert_eq!(
        init["actions"],
        json!(["fail", "open_album", "open_folder", "record"])
    );
    assert!(init.get("logic").is_none());
    assert!(init.get("manifest").is_none());
    let init_revision = init["revision"].as_u64().expect("revision");

    env.write_config(&format!("{base}{NEXT_PRESETS}"))?;
    let response = server.post_json("/api/reload", &json!({})).await?;
    assert!(response.status().is_success());

    let event: Value = serde_json::from_str(&socket.next_text().await?)?;
    assert_eq!(event["type"], json!("CONFIG_UPDATE"));
    assert!(event["revision"].as_u64().expect("revision") > init_revision);
    let snapshot: Value = server.get("/api/init").await?.json().await?;
    assert_eq!(
        snapshot["presets"],
        json!({
            "shelf": {
                "next": {
                    "label": "Next",
                    "predicate": false,
                    "sequence": { "order": "alpha", "reverse": true }
                }
            }
        })
    );
    assert_eq!(snapshot["filters"], json!(["owned"]));
    assert_eq!(snapshot["orders"], json!(["alpha"]));
    assert!(snapshot.get("logic").is_none());

    drop(socket);
    server.shutdown().await
}

/// One shelf Preset from INIT drives a View request and returns its targets
/// and projected trees.
/// This catches a Preset whose values cannot be sent straight to a View.
#[tokio::test]
async fn a_preset_drives_a_view() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let base = std::fs::read_to_string(env.config_path())?;
    env.write_config(&format!(
        "{base}\ndatamile.preset({{ \"shelf\", \"owned\" }}, {{\n    label = \"Owned\",\n    predicate = {{ filter = \"owned\" }},\n    sequence = {{ order = \"alpha\" }}\n}})\n"
    ))?;
    let mut server = TestServer::start(&env).await?;
    let mut socket = TestSocket::connect(&server).await?;
    let init: Value = serde_json::from_str(&socket.next_text().await?)?;
    let sessions: Value = serde_json::from_str(&socket.next_text().await?)?;
    assert_eq!(sessions["type"], json!("SESSIONS"));
    let preset = &init["presets"]["shelf"]["owned"];
    assert_eq!(preset["label"], json!("Owned"));

    let response = server
        .post_json(
            "/api/view",
            &json!({
                "predicate": preset["predicate"],
                "sequence": preset["sequence"],
                "branches": { "album": [["tags", "album"]] }
            }),
        )
        .await?;
    assert!(response.status().is_success());
    let body: Value = response.json().await?;
    assert_eq!(body["targets"][0]["media"], json!("album"));
    assert_eq!(
        body["trees"]["album"][body["targets"][0]["id"].as_str().expect("id")]["tags"]["album"],
        json!("A")
    );

    drop(socket);
    server.shutdown().await
}
