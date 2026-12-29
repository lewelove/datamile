//! Cover download error handling.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::thread;

use super::download_discogs_cover;

fn serve_cover(bytes: &'static str) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
    let address = listener.local_addr().expect("test server address");
    let handle = thread::spawn(move || {
        let (stream, _) = listener.accept().expect("accept request");
        let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
        let mut line = String::new();
        reader.read_line(&mut line).expect("read request line");
        let mut header = String::new();
        loop {
            header.clear();
            reader.read_line(&mut header).expect("read header");
            if header == "\r\n" || header.is_empty() {
                break;
            }
        }
        let mut stream = stream;
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bytes}",
            bytes.len()
        )
        .expect("write response");
    });
    (format!("http://{address}/cover.jpg"), handle)
}

/// A failed cover file write returns the write error.
///
/// The failure this catches is a download that ignores the destination write
/// error and reports success.
#[tokio::test]
async fn cover_write_failure_is_returned() {
    let root = tempfile::tempdir().expect("temp dir");
    let destination = root.path().join("missing/cover.jpg");
    let (url, server) = serve_cover("cover-bytes");

    let error = download_discogs_cover(&url, &destination)
        .await
        .expect_err("a missing destination parent must fail");
    server.join().expect("server thread");

    assert!(error.to_string().contains("cover.jpg"), "{error}");
    assert!(!destination.exists());
}
