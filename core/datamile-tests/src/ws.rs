//! A minimal WebSocket client for tests.
//!
//! It performs the HTTP upgrade by hand and reads server frames. The harness
//! therefore needs no WebSocket crate, and a test can still assert what the
//! server broadcasts.

use anyhow::{Context, Result};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::TestServer;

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

    /// Reads frames until one text frame arrives and returns its payload.
    pub async fn next_text(&mut self) -> Result<String> {
        loop {
            let (opcode, payload) = self.read_frame().await?;
            match opcode {
                0x1 => return String::from_utf8(payload).context("text frame"),
                0x8 => anyhow::bail!("the server closed the socket"),
                _ => {}
            }
        }
    }

    async fn read_frame(&mut self) -> Result<(u8, Vec<u8>)> {
        let header = self.read_exact(2).await?;
        let opcode = header[0] & 0x0f;
        let masked = header[1] & 0x80 != 0;
        let mut len = u64::from(header[1] & 0x7f);

        if len == 126 {
            let bytes = self.read_exact(2).await?;
            len = u64::from(u16::from_be_bytes([bytes[0], bytes[1]]));
        } else if len == 127 {
            let bytes = self.read_exact(8).await?;
            len = u64::from_be_bytes(bytes.try_into().expect("eight length bytes"));
        }

        let mask = if masked {
            Some(self.read_exact(4).await?)
        } else {
            None
        };

        let mut payload = self.read_exact(len as usize).await?;
        if let Some(mask) = mask {
            for (index, byte) in payload.iter_mut().enumerate() {
                *byte ^= mask[index % 4];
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
