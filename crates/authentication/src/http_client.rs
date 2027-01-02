//! Bounded, redirect-safe async HTTP transport abstractions for authentication endpoints.
//!
//! No secrets, tokens, or `Authorization` headers are ever emitted in `Debug` or error messages.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::watch;

use crate::microsoft_device::AuthError;
use crate::xbox_services::MAX_AUTH_RESPONSE_BYTES;

/// Default connect/request timeout for authentication HTTP calls.
pub const DEFAULT_AUTH_HTTP_TIMEOUT: Duration = Duration::from_secs(15);

/// Redacted HTTP request passed to [`AsyncHttpClient`].
#[derive(Clone)]
pub struct HttpRequest {
    pub method: &'static str,
    pub url: String,
    pub content_type: &'static str,
    pub bearer_token: Option<String>,
    pub body: String,
}

impl fmt::Debug for HttpRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpRequest")
            .field("method", &self.method)
            .field("url", &self.url)
            .field("content_type", &self.content_type)
            .field(
                "bearer_token",
                &self.bearer_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("body_len", &self.body.len())
            .finish()
    }
}

/// Bounded HTTP response body with status code.
#[derive(Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
}

impl fmt::Debug for HttpResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpResponse")
            .field("status", &self.status)
            .field("body_len", &self.body.len())
            .finish()
    }
}

/// Validates that a production endpoint URL strictly uses HTTPS.
pub fn validate_https_endpoint(url: &str) -> Result<(), AuthError> {
    if !url.starts_with("https://") {
        return Err(AuthError::InvalidResponse(
            "authentication endpoint must use HTTPS".into(),
        ));
    }
    Ok(())
}

/// Rejects HTTP redirect responses so bearer tokens and OAuth secrets cannot leak via redirects.
pub fn reject_redirect_status(status: u16) -> Result<(), AuthError> {
    if matches!(status, 301 | 302 | 303 | 307 | 308) {
        return Err(AuthError::Network(format!(
            "unexpected HTTP redirect status {status} rejected for security"
        )));
    }
    Ok(())
}

/// Boxed future alias for object-safe async HTTP execution.
pub type HttpFuture<'a> =
    Pin<Box<dyn Future<Output = Result<HttpResponse, AuthError>> + Send + 'a>>;

/// Asynchronous HTTP transport trait decoupling authentication orchestration from TLS libraries.
pub trait AsyncHttpClient: Send + Sync {
    fn execute<'a>(
        &'a self,
        req: HttpRequest,
        timeout: Duration,
        cancel: &'a mut watch::Receiver<bool>,
    ) -> HttpFuture<'a>;
}

/// Minimal bounded async HTTP/1.1 client over plain TCP loopback for deterministic mock-server
/// integration tests. Production HTTPS endpoints require a rustls TLS client (`reqwest` with
/// `rustls-tls` when added in a networked environment).
#[derive(Debug, Clone)]
pub struct LoopbackHttpClient {
    pub max_body_bytes: usize,
}

impl Default for LoopbackHttpClient {
    fn default() -> Self {
        Self {
            max_body_bytes: MAX_AUTH_RESPONSE_BYTES,
        }
    }
}

impl LoopbackHttpClient {
    pub fn new(max_body_bytes: usize) -> Self {
        Self { max_body_bytes }
    }
}

impl AsyncHttpClient for LoopbackHttpClient {
    fn execute<'a>(
        &'a self,
        req: HttpRequest,
        timeout: Duration,
        cancel: &'a mut watch::Receiver<bool>,
    ) -> HttpFuture<'a> {
        let max_bytes = self.max_body_bytes;
        Box::pin(async move {
            let addr = req
                .url
                .strip_prefix("http://")
                .ok_or_else(|| {
                    AuthError::InvalidResponse(
                        "LoopbackHttpClient only supports http:// loopback URLs".into(),
                    )
                })?
                .split('/')
                .next()
                .ok_or_else(|| AuthError::InvalidResponse("missing host in URL".into()))?
                .to_owned();
            let path = req
                .url
                .strip_prefix("http://")
                .and_then(|s| s.find('/').map(|idx| &s[idx..]))
                .unwrap_or("/");

            let fut = async {
                let mut stream = TcpStream::connect(&addr)
                    .await
                    .map_err(|e| AuthError::Network(format!("connect failed: {e}")))?;

                let mut raw_req = format!(
                    "{} {} HTTP/1.1\r\nHost: {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n",
                    req.method,
                    path,
                    addr,
                    req.content_type,
                    req.body.len()
                );
                if let Some(ref bearer) = req.bearer_token {
                    raw_req.push_str(&format!("Authorization: Bearer {bearer}\r\n"));
                }
                raw_req.push_str("\r\n");
                raw_req.push_str(&req.body);

                stream
                    .write_all(raw_req.as_bytes())
                    .await
                    .map_err(|e| AuthError::Network(format!("write failed: {e}")))?;
                stream
                    .flush()
                    .await
                    .map_err(|e| AuthError::Network(format!("flush failed: {e}")))?;

                let mut buf = Vec::with_capacity(4096);
                let mut chunk = [0u8; 4096];
                let hard_limit = max_bytes.saturating_add(16 * 1024);
                loop {
                    let n = stream
                        .read(&mut chunk)
                        .await
                        .map_err(|e| AuthError::Network(format!("read failed: {e}")))?;
                    if n == 0 {
                        break;
                    }
                    if buf.len().saturating_add(n) > hard_limit {
                        return Err(AuthError::InvalidResponse(
                            "HTTP response exceeded streaming size limit".into(),
                        ));
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }

                let text = String::from_utf8(buf)
                    .map_err(|_| AuthError::InvalidResponse("HTTP response not UTF-8".into()))?;
                let (head, body) = text
                    .split_once("\r\n\r\n")
                    .ok_or_else(|| AuthError::InvalidResponse("malformed HTTP response".into()))?;
                if body.len() > max_bytes {
                    return Err(AuthError::InvalidResponse(
                        "HTTP response body exceeded max allowed size".into(),
                    ));
                }
                let status_line = head.lines().next().unwrap_or("");
                let status: u16 = status_line
                    .split_whitespace()
                    .nth(1)
                    .and_then(|s| s.parse().ok())
                    .ok_or_else(|| AuthError::InvalidResponse("invalid HTTP status line".into()))?;
                reject_redirect_status(status)?;
                Ok(HttpResponse {
                    status,
                    body: body.to_owned(),
                })
            };

            tokio::select! {
                biased;
                _ = wait_cancel(cancel) => Err(AuthError::Cancelled),
                res = tokio::time::timeout(timeout, fut) => {
                    match res {
                        Ok(inner) => inner,
                        Err(_) => Err(AuthError::Network("authentication HTTP request timed out".into())),
                    }
                }
            }
        })
    }
}

async fn wait_cancel(cancel: &mut watch::Receiver<bool>) {
    loop {
        if *cancel.borrow() {
            return;
        }
        if cancel.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}
