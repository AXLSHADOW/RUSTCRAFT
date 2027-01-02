//! Secure local-only IPC & game readiness handshake (Stage A.5.4).
//!
//! Uses `127.0.0.1:0` loopback TCP with a per-launch 128-bit session token,
//! bounded line-delimited JSON (`MAX_IPC_MESSAGE_BYTES = 4096`), and bounded
//! event queues (`MAX_IPC_QUEUE = 64`).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

pub const MAX_IPC_MESSAGE_BYTES: usize = 4096;
pub const MAX_IPC_QUEUE: usize = 64;
pub const IPC_ENV_ADDR: &str = "OUTPOST_IPC_ADDR";
pub const IPC_ENV_TOKEN: &str = "OUTPOST_IPC_TOKEN";

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum IpcError {
    #[error("IPC bind/connect failed: {0}")]
    Io(String),
    #[error("malformed IPC message: {0}")]
    Malformed(String),
    #[error("IPC message exceeded maximum length ({MAX_IPC_MESSAGE_BYTES} bytes)")]
    Oversized,
    #[error("unauthorized IPC token")]
    Unauthorized,
    #[error("IPC client disconnected")]
    Disconnected,
    #[error("IPC timeout")]
    Timeout,
}

/// Exact readiness progression reported by the game process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadinessStage {
    ProcessCreated,
    ProcessInitialized,
    BevyInitialized,
    UiReady,
    ReadyForInteraction,
}

impl ReadinessStage {
    pub const fn label(self) -> &'static str {
        match self {
            Self::ProcessCreated => "Process created",
            Self::ProcessInitialized => "Game process initialized",
            Self::BevyInitialized => "Bevy engine initialized",
            Self::UiReady => "Game UI ready",
            Self::ReadyForInteraction => "Ready for interaction",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IpcMessage {
    Hello {
        token: String,
        pid: u32,
        version: String,
    },
    ReadinessUpdate {
        token: String,
        stage: ReadinessStage,
    },
    StatusUpdate {
        token: String,
        detail: String,
    },
    ErrorReport {
        token: String,
        message: String,
    },
    ShutdownRequest {
        token: String,
    },
    ShutdownAck {
        token: String,
    },
}

impl IpcMessage {
    pub fn token(&self) -> &str {
        match self {
            Self::Hello { token, .. }
            | Self::ReadinessUpdate { token, .. }
            | Self::StatusUpdate { token, .. }
            | Self::ErrorReport { token, .. }
            | Self::ShutdownRequest { token }
            | Self::ShutdownAck { token } => token,
        }
    }

    pub fn encode_line(&self) -> Result<Vec<u8>, IpcError> {
        let mut s = serde_json::to_string(self).map_err(|e| IpcError::Malformed(e.to_string()))?;
        if s.len() + 1 > MAX_IPC_MESSAGE_BYTES {
            return Err(IpcError::Oversized);
        }
        s.push('\n');
        Ok(s.into_bytes())
    }

    pub fn decode_line(line: &str, expected_token: &str) -> Result<Self, IpcError> {
        if line.len() > MAX_IPC_MESSAGE_BYTES {
            return Err(IpcError::Oversized);
        }
        let msg: Self = serde_json::from_str(line.trim_end())
            .map_err(|e| IpcError::Malformed(e.to_string()))?;
        if !constant_time_token_eq(msg.token().as_bytes(), expected_token.as_bytes()) {
            return Err(IpcError::Unauthorized);
        }
        Ok(msg)
    }
}

fn constant_time_token_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn read_bounded_line<R: Read>(reader: &mut BufReader<R>) -> Result<Option<String>, IpcError> {
    let mut buf = Vec::with_capacity(256);
    loop {
        let available = reader.fill_buf().map_err(|e| IpcError::Io(e.to_string()))?;
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            let s = String::from_utf8(buf).map_err(|e| IpcError::Malformed(e.to_string()))?;
            return Ok(Some(s));
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            if buf.len() + pos + 1 > MAX_IPC_MESSAGE_BYTES {
                return Err(IpcError::Oversized);
            }
            buf.extend_from_slice(&available[..=pos]);
            reader.consume(pos + 1);
            let s = String::from_utf8(buf).map_err(|e| IpcError::Malformed(e.to_string()))?;
            return Ok(Some(s));
        }
        if buf.len() + available.len() > MAX_IPC_MESSAGE_BYTES {
            return Err(IpcError::Oversized);
        }
        buf.extend_from_slice(available);
        let len = available.len();
        reader.consume(len);
    }
}

/// Launcher-side loopback IPC server listening on `127.0.0.1:0`.
pub struct LauncherIpcServer {
    addr: SocketAddr,
    token: String,
    rx: Mutex<Receiver<Result<IpcMessage, IpcError>>>,
    writer: Arc<Mutex<Option<TcpStream>>>,
}

impl LauncherIpcServer {
    pub fn start() -> Result<Self, IpcError> {
        let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| IpcError::Io(e.to_string()))?;
        let addr = listener
            .local_addr()
            .map_err(|e| IpcError::Io(e.to_string()))?;
        let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let (tx, rx): (SyncSender<Result<IpcMessage, IpcError>>, _) =
            mpsc::sync_channel(MAX_IPC_QUEUE);
        let writer = Arc::new(Mutex::new(None));
        let writer_clone = Arc::clone(&writer);
        let expected_token = token.clone();

        std::thread::Builder::new()
            .name("outpost-launcher-ipc".into())
            .spawn(move || {
                let Ok((stream, _peer)) = listener.accept() else {
                    return;
                };
                if let Ok(write_half) = stream.try_clone() {
                    *writer_clone.lock().unwrap() = Some(write_half);
                }
                let mut reader = BufReader::new(stream);
                loop {
                    match read_bounded_line(&mut reader) {
                        Ok(Some(line)) => {
                            let parsed = IpcMessage::decode_line(&line, &expected_token);
                            let is_err = parsed.is_err();
                            let _ = tx.try_send(parsed);
                            if is_err {
                                break;
                            }
                        }
                        Ok(None) => {
                            let _ = tx.try_send(Err(IpcError::Disconnected));
                            break;
                        }
                        Err(err) => {
                            let _ = tx.try_send(Err(err));
                            break;
                        }
                    }
                }
            })
            .map_err(|e| IpcError::Io(e.to_string()))?;

        Ok(Self {
            addr,
            token,
            rx: Mutex::new(rx),
            writer,
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    pub fn try_recv(&self) -> Option<Result<IpcMessage, IpcError>> {
        self.rx.lock().ok()?.try_recv().ok()
    }

    pub fn recv_timeout(&self, timeout: Duration) -> Result<IpcMessage, IpcError> {
        self.rx
            .lock()
            .map_err(|_| IpcError::Disconnected)?
            .recv_timeout(timeout)
            .map_err(|_| IpcError::Timeout)?
    }

    pub fn send_shutdown_request(&self) -> Result<(), IpcError> {
        let mut guard = self.writer.lock().unwrap();
        let Some(ref mut stream) = *guard else {
            return Err(IpcError::Disconnected);
        };
        let bytes = IpcMessage::ShutdownRequest {
            token: self.token.clone(),
        }
        .encode_line()?;
        stream
            .write_all(&bytes)
            .and_then(|_| stream.flush())
            .map_err(|e| IpcError::Io(e.to_string()))
    }
}

/// Client-side loopback IPC connection helper for local launcher IPC tests and integrations.
pub struct LauncherIpcStreamClient {
    token: String,
    stream: TcpStream,
}

impl LauncherIpcStreamClient {
    pub fn connect(addr: &str, token: &str, timeout: Duration) -> Result<Self, IpcError> {
        let parsed: SocketAddr = addr
            .parse()
            .map_err(|_| IpcError::Malformed("invalid IPC socket address".into()))?;
        if !parsed.ip().is_loopback() {
            return Err(IpcError::Unauthorized);
        }
        let stream = TcpStream::connect_timeout(&parsed, timeout)
            .map_err(|e| IpcError::Io(e.to_string()))?;
        let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
        Ok(Self {
            token: token.to_owned(),
            stream,
        })
    }

    pub fn send_hello(&mut self, pid: u32, version: &str) -> Result<(), IpcError> {
        self.send(&IpcMessage::Hello {
            token: self.token.clone(),
            pid,
            version: version.to_owned(),
        })
    }

    pub fn send_readiness(&mut self, stage: ReadinessStage) -> Result<(), IpcError> {
        self.send(&IpcMessage::ReadinessUpdate {
            token: self.token.clone(),
            stage,
        })
    }

    pub fn send(&mut self, msg: &IpcMessage) -> Result<(), IpcError> {
        let bytes = msg.encode_line()?;
        self.stream
            .write_all(&bytes)
            .and_then(|_| self.stream.flush())
            .map_err(|e| IpcError::Io(e.to_string()))
    }

    pub fn into_parts(self) -> (String, TcpStream) {
        (self.token, self.stream)
    }
}

/// Helper for reading incoming launcher messages on a background client thread.
pub fn read_client_incoming(
    reader: &mut BufReader<TcpStream>,
    expected_token: &str,
) -> Result<Option<IpcMessage>, IpcError> {
    match read_bounded_line(reader) {
        Ok(Some(line)) => IpcMessage::decode_line(&line, expected_token).map(Some),
        Ok(None) => Ok(None),
        Err(err) => Err(err),
    }
}
