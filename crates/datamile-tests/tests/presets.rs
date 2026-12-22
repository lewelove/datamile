//! Presets on the wire: `INIT` carries the nested `presets` map beside `logic`,
//! and `LOGIC_UPDATE` replaces it on a reload.

use anyhow::Result;
use datamile_tests::{TestEnv, TestServer, TestSocket};
use serde_json::{Value, json};

const PRESETS: &str = r#"
datamile.preset({ "shelf", "ambient" }, {
    label = "Ambient",
    set = { filter = "owned" },
    sequence = { order = "alpha" },
    filters = { "owned" },
    orders = { "alpha" },
    groupers = { "genre" }
})
datamile.preset({ "cabinet", "music" }, {
    presets = { { "shelf", "ambient" } }
})
"#;

const NEXT_PRESETS: &str = r#"
datamile.preset({ "shelf", "next" }, {
    label = "Next",
    set = false,
    sequence = { reverse = true }
})
"#;

/// `INIT` carries the full nested Preset map with defaults and references,
/// and a reload replaces the map.
/// This catches a wire that drops defaults, inlines children, or keeps stale
/// Presets after a reload.
#[tokio::test]
async fn presets_wire_and_reload() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let base = std::fs::read_to_string(env.config_path())?;
    env.write_config(&format!("{base}{PRESETS}"))?;

    let mut server = TestServer::start(&env).await?;
    let mut socket = TestSocket::connect(&server).await?;

    let init: Value = serde_json::from_str(&socket.next_text().await?)?;
    assert_eq!(init["type"], json!("INIT"));
    assert_eq!(
        init["presets"]["shelf"]["ambient"],
        json!({
            "label": "Ambient",
            "set": { "filter": "owned" },
            "sequence": { "order": "alpha", "reverse": false },
            "filters": ["owned"],
            "orders": ["alpha"],
            "groupers": ["genre"]
        })
    );
    assert_eq!(
        init["presets"]["cabinet"]["music"],
        json!({
            "set": true,
            "sequence": { "reverse": false },
            "presets": [["shelf", "ambient"]]
        })
    );
    let keys: Vec<&str> = init["presets"]
        .as_object()
        .expect("presets object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys, ["cabinet", "shelf"]);
    assert!(init.get("manifest").is_none());
    assert!(init["logic"]["filters"].is_object());

    env.write_config(&format!("{base}{NEXT_PRESETS}"))?;
    let response = server.post_json("/api/reload", &json!({})).await?;
    assert!(response.status().is_success());

    let event: Value = serde_json::from_str(&socket.next_text().await?)?;
    assert_eq!(event["type"], json!("LOGIC_UPDATE"));
    assert!(event.get("manifest").is_none());
    assert_eq!(
        event["presets"],
        json!({
            "shelf": {
                "next": {
                    "label": "Next",
                    "set": false,
                    "sequence": { "reverse": true }
                }
            }
        })
    );

    drop(socket);
    server.shutdown().await
}

/// One shelf Preset from INIT drives a View request and returns its rows.
/// This catches a Preset whose set or sequence cannot be sent straight to
/// `POST /api/view`.
#[tokio::test]
async fn a_preset_drives_a_view() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let base = std::fs::read_to_string(env.config_path())?;
    env.write_config(&format!(
        "{base}\ndatamile.preset({{ \"shelf\", \"owned\" }}, {{\n    label = \"Owned\",\n    set = {{ filter = \"owned\" }},\n    sequence = {{ order = \"alpha\" }}\n}})\n"
    ))?;
    let mut server = TestServer::start(&env).await?;
    let mut socket = TestSocket::connect(&server).await?;
    let init: Value = serde_json::from_str(&socket.next_text().await?)?;
    let preset = &init["presets"]["shelf"]["owned"];
    assert_eq!(preset["label"], json!("Owned"));

    let response = server
        .post_json(
            "/api/view",
            &json!({
                "set": preset["set"],
                "sequence": preset["sequence"],
                "branches": [["tags", "album"]]
            }),
        )
        .await?;
    assert!(response.status().is_success());
    let body: Value = response.json().await?;
    assert_eq!(body["targets"][0]["media"], json!("album"));
    assert!(body["targets"][0]["tree"]["tags"]["album"].is_string());

    drop(socket);
    server.shutdown().await
}
