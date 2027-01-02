//! Contract and HTTP behavior of the shared `MusicBrainz` client.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

use serde_json::json;

use super::{MusicBrainzClient, MusicBrainzTarget, parse_musicbrainz_url};

fn response(status: u16, body: &str) -> String {
    format!(
        "HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn serve(responses: Vec<String>) -> (String, thread::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
    let address = listener.local_addr().expect("test server address");
    let requests = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&requests);

    let handle = thread::spawn(move || {
        for response in responses {
            let (stream, _) = listener.accept().expect("accept request");
            let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
            let mut line = String::new();
            reader.read_line(&mut line).expect("read request line");
            captured
                .lock()
                .expect("requests")
                .push(line.trim().to_string());
            let mut rest = String::new();
            loop {
                rest.clear();
                reader.read_line(&mut rest).expect("read header");
                if rest == "\r\n" || rest.is_empty() {
                    break;
                }
            }
            let mut stream = stream;
            stream
                .write_all(response.as_bytes())
                .expect("write response");
        }
        let requests = requests.lock().expect("requests");
        requests.clone()
    });

    (format!("http://{address}"), handle)
}

/// Release and release-group page URLs parse into their target ids.
///
/// The failure this catches is one program accepting a URL shape that the
/// other program rejects.
#[test]
fn parses_release_and_release_group_urls() {
    assert_eq!(
        parse_musicbrainz_url(
            "https://musicbrainz.org/release/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee?tab=credits"
        ),
        Some(MusicBrainzTarget::Release(
            "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee".to_string()
        ))
    );
    assert_eq!(
        parse_musicbrainz_url(
            "https://musicbrainz.org/release-group/11111111-2222-3333-4444-555555555555/cover-art"
        ),
        Some(MusicBrainzTarget::ReleaseGroup(
            "11111111-2222-3333-4444-555555555555".to_string()
        ))
    );
    assert_eq!(parse_musicbrainz_url("https://example.com/release/x"), None);
}

/// A zero retry budget makes one request and returns the failing status.
///
/// The failure this catches is a shared client that retries when the caller
/// asked for no retry budget.
#[tokio::test]
async fn zero_retry_budget_makes_one_request() {
    let (base_url, server) = serve(vec![response(500, "{}")]);
    let client = MusicBrainzClient::at(base_url).expect("client");

    let error = client
        .fetch_release("missing", 0)
        .await
        .expect_err("a 500 must fail without a retry budget");
    let requests = server.join().expect("server thread");

    assert!(error.to_string().contains("500"), "{error}");
    assert_eq!(requests.len(), 1);
}

/// A non-zero retry budget retries a retryable status and returns the answer.
///
/// The failure this catches is a retry budget that never retries or that fails
/// after a retryable response.
#[tokio::test]
async fn retry_budget_retries_a_retryable_status() {
    let (base_url, server) = serve(vec![
        response(429, "{}"),
        response(200, r#"{"id":"release-id"}"#),
    ]);
    let client = MusicBrainzClient::at(base_url).expect("client");

    let value = client
        .fetch_release("release-id", 1)
        .await
        .expect("the retry must return the second response");
    let requests = server.join().expect("server thread");

    assert_eq!(value, json!({ "id": "release-id" }));
    assert_eq!(requests.len(), 2);
}

/// Paginated releases request 100 per page and keep every page.
///
/// The failure this catches is a page size other than 100 that drops releases
/// past the first page.
#[tokio::test]
async fn browse_all_releases_uses_100_per_page() {
    let (base_url, server) = serve(vec![
        response(200, r#"{"release-count":2,"releases":[{"id":"one"}]}"#),
        response(200, r#"{"release-count":2,"releases":[{"id":"two"}]}"#),
    ]);
    let client = MusicBrainzClient::at(base_url).expect("client");

    let value = client
        .browse_all_releases("group-id", 0)
        .await
        .expect("both pages");
    let requests = server.join().expect("server thread");

    assert_eq!(value.as_array().map(Vec::len), Some(2));
    assert_eq!(requests.len(), 2);
    assert!(
        requests[0].contains("limit=100&offset=0"),
        "{}",
        requests[0]
    );
    assert!(
        requests[1].contains("limit=100&offset=1"),
        "{}",
        requests[1]
    );
}
