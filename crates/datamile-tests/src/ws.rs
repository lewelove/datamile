//! A minimal WebSocket client for tests.
//!
//! It performs the HTTP upgrade by hand and reads server frames. The harness
//! therefore needs no WebSocket crate, and a test can still assert what the
//! server broadcasts.

use anyhow::{Context, Result};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::TestServer;

/// A text frame with the FIN bit set.
const FIN_TEXT_FRAME: u8 = 0x81;
/// Opcode of a text frame.
const OPCODE_TEXT: u8 = 0x1;
/// Opcode of a close frame.
const OPCODE_CLOSE: u8 = 0x8;
/// The low nibble of the first header byte holds the opcode.
const OPCODE_MASK: u8 = 0x0f;
/// The high bit of the second header byte marks a masked frame.
const MASK_BIT: u8 = 0x80;
/// The low seven bits of the second header byte hold a short length.
const LENGTH_MASK: u8 = 0x7f;
/// A length of 126 means the next two bytes hold the real length.
const LENGTH_EXTENDED_16: u8 = 126;
/// A length of 127 means the next eight bytes hold the real length.
const LENGTH_EXTENDED_64: u8 = 127;
/// A client picks the mask key; any value works, so a fixed one keeps tests
/// stable.
const MASK_KEY: [u8; 4] = [0x12, 0x34, 0x56, 0x78];
/// A close frame carries a two-byte status code before its reason text.
const CLOSE_CODE_BYTES: usize = 2;
/// A frame's fixed overhead: two header bytes, an eight-byte length and a
/// four-byte mask.
const FRAME_OVERHEAD: usize = 14;

/// One upgraded `/ws` connection plus the first two frames.
pub struct TestHandshake {
    pub socket: TestSocket,
    pub init: Value,
    pub sessions: Value,
}

/// One upgraded `/ws` connection.
pub struct TestSocket {
    stream: TcpStream,
}

impl TestSocket {
    /// Opens `/ws` on `server` and completes the upgrade.
    pub async fn connect(server: &TestServer) -> Result<Self> {
        let authority = server
            .base_url()
            .strip_prefix("http://")
            .context("base url is http")?
            .to_string();
        let mut stream = TcpStream::connect(&authority)
            .await
            .with_context(|| format!("connect {authority}"))?;

        let request = format!(
            "GET /ws HTTP/1.1\r\n\
             Host: {authority}\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
             Sec-WebSocket-Version: 13\r\n\r\n"
        );
        stream
            .write_all(request.as_bytes())
            .await
            .context("write upgrade")?;

        // Read the response headers one byte at a time, so no frame bytes are
        // consumed before the upgrade is complete.
        let mut header = Vec::new();
        loop {
            let mut byte = [0u8; 1];
            stream.read_exact(&mut byte).await.context("read upgrade")?;
            header.push(byte[0]);
            if header.ends_with(b"\r\n\r\n") {
                break;
            }
        }

        anyhow::ensure!(
            header.starts_with(b"HTTP/1.1 101"),
            "websocket upgrade failed: {}",
            String::from_utf8_lossy(&header)
        );

        Ok(Self { stream })
    }

    /// Opens `/ws`, reads `INIT`, and then reads the full `SESSIONS` frame.
    pub async fn connect_with_frames(server: &TestServer) -> Result<TestHandshake> {
        let mut socket = Self::connect(server).await?;
        let init: Value = serde_json::from_str(&socket.next_text().await?)?;
        anyhow::ensure!(init["type"] == json!("INIT"), "first frame: {init}");
        let sessions: Value = serde_json::from_str(&socket.next_text().await?)?;
        anyhow::ensure!(
            sessions["type"] == json!("SESSIONS"),
            "second frame: {sessions}"
        );
        anyhow::ensure!(
            sessions["revision"] == init["revision"],
            "session revision differs from INIT"
        );
        Ok(TestHandshake {
            socket,
            init,
            sessions,
        })
    }

    /// Sends one masked text frame, the way a browser client does.
    pub async fn send_text(&mut self, payload: &str) -> Result<()> {
        let bytes = payload.as_bytes();
        let mut frame = Vec::with_capacity(bytes.len() + FRAME_OVERHEAD);
        frame.push(FIN_TEXT_FRAME);

        if bytes.len() < usize::from(LENGTH_EXTENDED_16) {
            // The branch guarantees the length fits one byte.
            frame.push(MASK_BIT | (bytes.len() as u8));
        } else if u16::try_from(bytes.len()).is_ok() {
            frame.push(MASK_BIT | LENGTH_EXTENDED_16);
            // The branch guarantees the length fits two bytes.
            frame.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
        } else {
            frame.push(MASK_BIT | LENGTH_EXTENDED_64);
            frame.extend_from_slice(&(bytes.len() as u64).to_be_bytes());
        }

        frame.extend_from_slice(&MASK_KEY);
        for (index, byte) in bytes.iter().enumerate() {
            frame.push(byte ^ MASK_KEY[index % MASK_KEY.len()]);
        }

        self.stream.write_all(&frame).await.context("write frame")?;
        Ok(())
    }

    /// Reads frames until one text frame arrives and returns its payload.
    pub async fn next_text(&mut self) -> Result<String> {
        loop {
            let (opcode, payload) = self.read_frame().await?;
            match opcode {
                OPCODE_TEXT => return String::from_utf8(payload).context("text frame"),
                OPCODE_CLOSE => {
                    let (code, reason) = close_frame_parts(&payload);
                    anyhow::bail!("the server closed the socket ({code}): {reason}");
                }
                _ => {}
            }
        }
    }

    async fn read_frame(&mut self) -> Result<(u8, Vec<u8>)> {
        let header = self.read_exact(2).await?;
        let opcode = header[0] & OPCODE_MASK;
        let masked = header[1] & MASK_BIT != 0;
        let mut len = u64::from(header[1] & LENGTH_MASK);

        if len == u64::from(LENGTH_EXTENDED_16) {
            let bytes = self.read_exact(2).await?;
            len = u64::from(u16::from_be_bytes([bytes[0], bytes[1]]));
        } else if len == u64::from(LENGTH_EXTENDED_64) {
            let bytes = self.read_exact(8).await?;
            len = u64::from_be_bytes(bytes.try_into().expect("eight length bytes"));
        }

        let mask = if masked {
            Some(self.read_exact(MASK_KEY.len()).await?)
        } else {
            None
        };

        let mut payload = self.read_exact(len as usize).await?;
        if let Some(mask) = mask {
            for (index, byte) in payload.iter_mut().enumerate() {
                *byte ^= mask[index % mask.len()];
            }
        }

        Ok((opcode, payload))
    }

    async fn read_exact(&mut self, len: usize) -> Result<Vec<u8>> {
        let mut buffer = vec![0u8; len];
        self.stream
            .read_exact(&mut buffer)
            .await
            .context("read frame")?;
        Ok(buffer)
    }
}

fn close_frame_parts(payload: &[u8]) -> (u16, String) {
    if payload.len() < CLOSE_CODE_BYTES {
        return (0, String::new());
    }
    let code = u16::from_be_bytes([payload[0], payload[1]]);
    let reason = String::from_utf8_lossy(&payload[CLOSE_CODE_BYTES..]).into_owned();
    (code, reason)
}
