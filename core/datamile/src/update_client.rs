//! The daemon side of `datamile update`: the request, the NDJSON line parser
//! and the loopback client. The pass itself runs in `datamile-media`.

use std::path::PathBuf;

use anyhow::{Context, Result};
use datamile_media::{ForceMode, PassResult, UpdateEvent, UpdateSink};
use datamile_server::UpdateRequest;

#[cfg(test)]
mod tests;

/// Streams a pass from the daemon, rendering each event through `sink`.
///
/// An unterminated stream is an error: a dropped `Finished` must never turn a
/// failure into a success.
pub async fn delegate(
    base_url: &str,
    path: Option<PathBuf>,
    media_type: Option<String>,
    force: ForceMode,
    jobs: Option<usize>,
    sink: &dyn UpdateSink,
) -> Result<PassResult> {
    let body = UpdateRequest {
        path: path.map(|p| p.to_string_lossy().to_string()),
        media_type,
        entities: Vec::new(),
        force: force == ForceMode::Force,
        jobs,
    };

    let mut response = local_client()
        .post(format!("{base_url}/api/update"))
        .json(&body)
        .send()
        .await
        .context("Failed to reach the running daemon")?;

    if !response.status().is_success() {
        let text = response.text().await.unwrap_or_default();
        anyhow::bail!("Daemon update failed: {text}");
    }

    let mut finished = None;
    let mut buffer = String::new();

    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => buffer.push_str(&String::from_utf8_lossy(&chunk)),
            Ok(None) => break,
            Err(e) => return Err(e).context("Update stream broke"),
        }

        while let Some(position) = buffer.find('\n') {
            let line: String = buffer.drain(..=position).collect();
            if let Some(event) = parse_event(&line, sink) {
                finished = Some(event);
            }
        }
    }

    if let Some(event) = parse_event(&buffer, sink) {
        finished = Some(event);
    }

    finished.context("The update stream ended without a Finished event")
}

/// Every call here is loopback, so an `HTTP_PROXY` in the environment must not
/// route it.
pub fn local_client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap_or_default()
}

fn parse_event(line: &str, sink: &dyn UpdateSink) -> Option<PassResult> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }

    let Ok(event) = serde_json::from_str::<UpdateEvent>(line) else {
        log::warn!("Ignoring an unreadable update line: {line}");
        return None;
    };
    sink.event(&event);

    match event {
        UpdateEvent::Finished {
            discovered,
            added,
            updated,
            unchanged,
            removed,
            failed,
        } => Some(PassResult {
            discovered,
            added,
            updated,
            unchanged,
            removed,
            failed,
        }),
        _ => None,
    }
}
