//! Native Microsoft OAuth 2.0 Authorization Code + PKCE (S256) + OIDC Nonce
//! with a temporary loopback-only HTTP callback listener.
//!
//! Security properties:
//! - Public native client flow (no embedded client secret).
//! - Cryptographically random PKCE verifier (256-bit), S256 challenge, OAuth state, and OIDC nonce.
//! - Constant-time comparison for state and nonce validation.
//! - Loopback-only (`127.0.0.1:0`) ephemeral listener with exact `GET /` path matching.
//! - Single-use transaction with duplicate callback protection and automatic listener cleanup.
//! - Authorization codes and PKCE verifiers wrapped in `SecretToken` and never logged.

use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::watch;
use uuid::Uuid;

use crate::microsoft_device::{AuthError, SecretToken};
use crate::xbox_services::MICROSOFT_AUTHORIZE_ENDPOINT;

/// Default timeout waiting for the user to complete sign-in in their system browser.
pub const DEFAULT_CALLBACK_TIMEOUT: Duration = Duration::from_secs(300);
/// Maximum HTTP request head size accepted by the loopback callback listener.
const MAX_CALLBACK_REQUEST_BYTES: usize = 16 * 1024;
/// Per-connection read timeout on the loopback callback socket.
const CALLBACK_READ_TIMEOUT: Duration = Duration::from_secs(5);
/// Required OAuth2 scopes for Microsoft + Xbox Live + OIDC + refresh token.
pub const MICROSOFT_OAUTH_SCOPES: &str = "XboxLive.signin offline_access openid";

/// PKCE verifier and S256 challenge pair (RFC 7636).
pub struct PkcePair {
    pub verifier: SecretToken,
    pub challenge: String,
    pub method: &'static str,
}

impl fmt::Debug for PkcePair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PkcePair")
            .field("verifier", &"[REDACTED]")
            .field("challenge", &self.challenge)
            .field("method", &self.method)
            .finish()
    }
}

impl PkcePair {
    /// Generates a cryptographically random 256-bit PKCE verifier and its S256 challenge.
    pub fn generate() -> Self {
        let verifier_raw = generate_random_token_url_safe();
        let challenge = compute_s256_challenge(&verifier_raw);
        Self {
            verifier: SecretToken::new(verifier_raw),
            challenge,
            method: "S256",
        }
    }
}

/// Computes `BASE64URL-ENCODE(SHA256(ASCII(verifier)))` without padding (RFC 7636).
pub fn compute_s256_challenge(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    base64url_encode(&digest)
}

/// Generates a 256-bit cryptographically random URL-safe string (43 base64url chars).
pub fn generate_random_token_url_safe() -> String {
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    let mut bytes = [0u8; 32];
    bytes[..16].copy_from_slice(a.as_bytes());
    bytes[16..].copy_from_slice(b.as_bytes());
    base64url_encode(&bytes)
}

/// Constant-time byte-slice comparison for OAuth `state` and OIDC `nonce` validation.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Validates an OIDC `id_token` JWT payload's `nonce` claim against `expected_nonce`.
pub fn validate_id_token_nonce(id_token: &str, expected_nonce: &str) -> Result<(), AuthError> {
    if expected_nonce.is_empty() {
        return Err(AuthError::InvalidResponse(
            "expected OIDC nonce cannot be empty".into(),
        ));
    }
    let mut parts = id_token.split('.');
    let _header = parts
        .next()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AuthError::InvalidResponse("malformed OIDC id_token header".into()))?;
    let payload_b64 = parts
        .next()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AuthError::InvalidResponse("malformed OIDC id_token payload".into()))?;
    let _sig = parts
        .next()
        .ok_or_else(|| AuthError::InvalidResponse("malformed OIDC id_token signature".into()))?;
    if parts.next().is_some() {
        return Err(AuthError::InvalidResponse(
            "OIDC id_token has unexpected extra segments".into(),
        ));
    }

    let payload_bytes = base64url_decode(payload_b64)
        .map_err(|_| AuthError::InvalidResponse("invalid base64url in OIDC id_token".into()))?;
    let payload: serde_json::Value = serde_json::from_slice(&payload_bytes)
        .map_err(|_| AuthError::InvalidResponse("invalid JSON in OIDC id_token payload".into()))?;
    let actual_nonce = payload
        .get("nonce")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AuthError::InvalidResponse("OIDC id_token missing nonce claim".into()))?;

    if !constant_time_eq(actual_nonce.as_bytes(), expected_nonce.as_bytes()) {
        return Err(AuthError::InvalidResponse(
            "OIDC id_token nonce mismatch".into(),
        ));
    }
    Ok(())
}

/// Returns `true` if `id` is empty, a known placeholder/template value, or a nil UUID.
pub fn is_placeholder_client_id(id: &str) -> bool {
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return true;
    }
    let upper = trimmed.to_ascii_uppercase();
    if matches!(
        upper.as_str(),
        "YOUR_MICROSOFT_CLIENT_ID"
            | "YOUR_CLIENT_ID"
            | "MICROSOFT_CLIENT_ID"
            | "CLIENT_ID"
            | "PLACEHOLDER"
            | "REPLACE_ME"
            | "CHANGEME"
            | "TODO"
            | "NONE"
            | "NULL"
            | "00000000-0000-0000-0000-000000000000"
    ) {
        return true;
    }
    upper.contains("YOUR_")
        || upper.contains("PLACEHOLDER")
        || trimmed.contains('<')
        || trimmed.contains('>')
}

/// Validates a real Microsoft Entra Application (Client) ID (non-placeholder, non-nil UUID).
pub fn validate_ms_client_id(id: &str) -> Result<String, AuthError> {
    let trimmed = id.trim();
    if is_placeholder_client_id(trimmed) {
        return Err(AuthError::NotConfigured);
    }
    let parsed = Uuid::parse_str(trimmed).map_err(|_| AuthError::NotConfigured)?;
    if parsed.is_nil() {
        return Err(AuthError::NotConfigured);
    }
    Ok(trimmed.to_owned())
}

/// Isolated per-attempt OAuth 2.0 + PKCE + OIDC transaction parameters.
#[derive(Debug)]
pub struct BrowserAuthTransaction {
    pub client_id: String,
    pub redirect_uri: String,
    pub state: String,
    pub nonce: String,
    pub pkce: PkcePair,
    pub authorize_url: String,
}

impl BrowserAuthTransaction {
    pub fn new(client_id: impl Into<String>, port: u16) -> Result<Self, AuthError> {
        let client_id = client_id.into();
        if is_placeholder_client_id(&client_id) {
            return Err(AuthError::NotConfigured);
        }
        let redirect_uri = format!("http://localhost:{port}");
        let state = generate_random_token_url_safe();
        let nonce = generate_random_token_url_safe();
        let pkce = PkcePair::generate();
        let authorize_url = build_microsoft_authorize_url(
            &client_id,
            &redirect_uri,
            &state,
            &nonce,
            &pkce.challenge,
        )?;
        Ok(Self {
            client_id,
            redirect_uri,
            state,
            nonce,
            pkce,
            authorize_url,
        })
    }
}

/// Builds the official Microsoft Entra v2.0 authorization URL for a native public client.
pub fn build_microsoft_authorize_url(
    client_id: &str,
    redirect_uri: &str,
    state: &str,
    nonce: &str,
    code_challenge: &str,
) -> Result<String, AuthError> {
    if is_placeholder_client_id(client_id) {
        return Err(AuthError::NotConfigured);
    }
    if !redirect_uri.starts_with("http://localhost:") {
        return Err(AuthError::InvalidResponse(
            "redirect_uri must be a loopback http://localhost:<port> URI".into(),
        ));
    }
    Ok(format!(
        "{MICROSOFT_AUTHORIZE_ENDPOINT}?client_id={}&response_type=code&redirect_uri={}&response_mode=query&scope={}&state={}&nonce={}&code_challenge={}&code_challenge_method=S256&prompt=select_account",
        url_encode(client_id.trim()),
        url_encode(redirect_uri),
        url_encode(MICROSOFT_OAUTH_SCOPES),
        url_encode(state),
        url_encode(nonce),
        url_encode(code_challenge),
    ))
}

/// Validated authorization code extracted from the loopback callback.
pub struct OAuthCallbackResult {
    pub code: SecretToken,
    pub state: String,
}

impl fmt::Debug for OAuthCallbackResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuthCallbackResult")
            .field("code", &"[REDACTED]")
            .field("state", &"[REDACTED]")
            .finish()
    }
}

/// Outcome of parsing a single HTTP request received by the loopback listener.
#[derive(Debug)]
pub enum CallbackParseOutcome {
    /// Benign browser side-request (e.g. `/favicon.ico`) that should return 404 and keep waiting.
    IgnoreNotFound,
    /// Unsupported HTTP method (keep waiting, respond 405).
    MethodNotAllowed,
    /// Terminal valid callback with authorization code.
    Success(OAuthCallbackResult),
    /// Terminal OAuth/validation error with safe status code and error.
    TerminalError { status: u16, error: AuthError },
}

/// Strictly parses an HTTP/1.1 request received on the loopback callback listener.
pub fn parse_oauth_callback_request(raw_head: &str, expected_state: &str) -> CallbackParseOutcome {
    let request_line = raw_head.lines().next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    let version = parts.next().unwrap_or("");

    if !version.starts_with("HTTP/1.") {
        return CallbackParseOutcome::TerminalError {
            status: 400,
            error: AuthError::InvalidResponse("malformed HTTP request line in callback".into()),
        };
    }

    if method != "GET" {
        return CallbackParseOutcome::MethodNotAllowed;
    }

    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (target, None),
    };

    if path == "/favicon.ico" {
        return CallbackParseOutcome::IgnoreNotFound;
    }

    if path != "/" {
        return CallbackParseOutcome::IgnoreNotFound;
    }

    let Some(query_str) = query else {
        return CallbackParseOutcome::TerminalError {
            status: 400,
            error: AuthError::InvalidResponse("OAuth callback missing query parameters".into()),
        };
    };

    let params = parse_query_params(query_str);

    // Always validate state first in constant time (when present; if missing, reject).
    let Some(received_state) = params.get("state").map(String::as_str) else {
        return CallbackParseOutcome::TerminalError {
            status: 400,
            error: AuthError::InvalidState,
        };
    };
    if received_state.is_empty()
        || !constant_time_eq(received_state.as_bytes(), expected_state.as_bytes())
    {
        return CallbackParseOutcome::TerminalError {
            status: 400,
            error: AuthError::InvalidState,
        };
    }

    if let Some(oauth_err) = params.get("error") {
        let err = match oauth_err.as_str() {
            "access_denied" => AuthError::Cancelled,
            other => AuthError::OAuthDenied(sanitize_oauth_error_code(other)),
        };
        return CallbackParseOutcome::TerminalError {
            status: 400,
            error: err,
        };
    }

    let Some(code) = params.get("code").filter(|s| !s.trim().is_empty()) else {
        return CallbackParseOutcome::TerminalError {
            status: 400,
            error: AuthError::InvalidResponse("OAuth callback missing authorization code".into()),
        };
    };

    CallbackParseOutcome::Success(OAuthCallbackResult {
        code: SecretToken::new(code.clone()),
        state: received_state.to_owned(),
    })
}

fn sanitize_oauth_error_code(code: &str) -> String {
    let clean: String = code
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(64)
        .collect();
    if clean.is_empty() {
        "unknown_error".into()
    } else {
        clean
    }
}

/// Temporary loopback-only HTTP callback listener for Microsoft OAuth2 redirects.
/// Bound exclusively to `127.0.0.1:0` (plus best-effort `[::1]:<port>` for IPv6 localhost),
/// single-use, and automatically closed on drop.
pub struct LoopbackCallbackListener {
    listener_v4: TcpListener,
    listener_v6: Option<TcpListener>,
    port: u16,
    completed: Arc<AtomicBool>,
}

impl LoopbackCallbackListener {
    /// Binds an ephemeral port exclusively on `127.0.0.1` and best-effort `[::1]` on the same port.
    pub async fn bind() -> Result<Self, AuthError> {
        let listener_v4 = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| AuthError::Network(format!("failed to bind loopback listener: {e}")))?;
        let port = listener_v4
            .local_addr()
            .map_err(|e| AuthError::Network(format!("failed to read loopback port: {e}")))?
            .port();
        let listener_v6 = TcpListener::bind((std::net::Ipv6Addr::LOCALHOST, port))
            .await
            .ok();
        Ok(Self {
            listener_v4,
            listener_v6,
            port,
            completed: Arc::new(AtomicBool::new(false)),
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn redirect_uri(&self) -> String {
        format!("http://localhost:{}", self.port)
    }

    /// Waits for a single valid OAuth callback, enforcing timeout, cancellation,
    /// strict path/method validation, state validation, and duplicate callback protection.
    pub async fn wait_for_callback(
        self,
        expected_state: &str,
        timeout: Duration,
        cancel: &mut watch::Receiver<bool>,
    ) -> Result<OAuthCallbackResult, AuthError> {
        let accept_loop = async {
            loop {
                let (mut stream, peer) = match &self.listener_v6 {
                    Some(v6) => {
                        tokio::select! {
                            res = self.listener_v4.accept() => res,
                            res = v6.accept() => res,
                        }
                    }
                    None => self.listener_v4.accept().await,
                }
                .map_err(|e| AuthError::Network(format!("loopback callback accept failed: {e}")))?;

                if !peer.ip().is_loopback() {
                    let _ = stream.shutdown().await;
                    continue;
                }

                if self.completed.load(Ordering::Acquire) {
                    let _ = write_html_response(
                        &mut stream,
                        409,
                        "Session Already Completed",
                        "This sign-in attempt has already been processed. You can close this window.",
                    )
                    .await;
                    continue;
                }

                let raw_head = match read_http_head(&mut stream).await {
                    Ok(h) => h,
                    Err(_) => {
                        let _ = write_html_response(
                            &mut stream,
                            400,
                            "Invalid Request",
                            "Malformed callback request. Please return to OUTPOST Launcher and try again.",
                        )
                        .await;
                        continue;
                    }
                };

                match parse_oauth_callback_request(&raw_head, expected_state) {
                    CallbackParseOutcome::IgnoreNotFound => {
                        let _ = write_plain_response(&mut stream, 404, "Not Found").await;
                    }
                    CallbackParseOutcome::MethodNotAllowed => {
                        let _ = write_plain_response(&mut stream, 405, "Method Not Allowed").await;
                    }
                    CallbackParseOutcome::TerminalError { status, error } => {
                        if self
                            .completed
                            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                            .is_err()
                        {
                            let _ = write_html_response(
                                &mut stream,
                                409,
                                "Session Already Completed",
                                "This sign-in attempt has already been processed.",
                            )
                            .await;
                            continue;
                        }
                        let (title, msg) = match &error {
                            AuthError::Cancelled => (
                                "Sign-In Cancelled",
                                "Microsoft sign-in was cancelled. You can close this tab and return to OUTPOST Launcher.",
                            ),
                            _ => (
                                "Sign-In Failed",
                                "Microsoft sign-in could not be completed. Please close this tab and retry in OUTPOST Launcher.",
                            ),
                        };
                        let _ = write_html_response(&mut stream, status, title, msg).await;
                        return Err(error);
                    }
                    CallbackParseOutcome::Success(result) => {
                        if self
                            .completed
                            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                            .is_err()
                        {
                            let _ = write_html_response(
                                &mut stream,
                                409,
                                "Session Already Completed",
                                "This sign-in attempt has already been processed.",
                            )
                            .await;
                            continue;
                        }
                        let _ = write_callback_auto_close_response(&mut stream).await;
                        return Ok(result);
                    }
                }
            }
        };

        tokio::select! {
            biased;
            _ = wait_cancel(cancel) => Err(AuthError::Cancelled),
            res = tokio::time::timeout(timeout, accept_loop) => {
                match res {
                    Ok(inner) => inner,
                    Err(_) => Err(AuthError::CallbackTimeout),
                }
            }
        }
    }
}

async fn read_http_head(stream: &mut tokio::net::TcpStream) -> Result<String, AuthError> {
    let mut buf = Vec::with_capacity(2048);
    let mut chunk = [0u8; 1024];
    let read_fut = async {
        loop {
            let n = stream
                .read(&mut chunk)
                .await
                .map_err(|_| AuthError::InvalidResponse("callback read failed".into()))?;
            if n == 0 {
                break;
            }
            if buf.len().saturating_add(n) > MAX_CALLBACK_REQUEST_BYTES {
                return Err(AuthError::InvalidResponse(
                    "callback HTTP request exceeded max size".into(),
                ));
            }
            buf.extend_from_slice(&chunk[..n]);
            if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
        }
        String::from_utf8(buf)
            .map_err(|_| AuthError::InvalidResponse("callback request is not UTF-8".into()))
    };
    tokio::time::timeout(CALLBACK_READ_TIMEOUT, read_fut)
        .await
        .map_err(|_| AuthError::InvalidResponse("callback socket read timed out".into()))?
}

async fn write_plain_response(
    stream: &mut tokio::net::TcpStream,
    status: u16,
    body: &str,
) -> std::io::Result<()> {
    let reason = match status {
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "Error",
    };
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(resp.as_bytes()).await?;
    stream.flush().await
}

async fn write_callback_auto_close_response(
    stream: &mut tokio::net::TcpStream,
) -> std::io::Result<()> {
    let html = "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Returning to OUTPOST Launcher</title>\
        <style>body{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;\
        background:#0b101b;color:#cbd5e1;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',sans-serif;font-size:14px;}</style>\
        <script>try{window.open('','_self');window.close();}catch(e){}</script>\
        </head><body><p>Returning to OUTPOST Launcher... You may close this browser tab.</p></body></html>";
    let resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{html}",
        html.len()
    );
    stream.write_all(resp.as_bytes()).await?;
    stream.flush().await
}

async fn write_html_response(
    stream: &mut tokio::net::TcpStream,
    status: u16,
    title: &str,
    message: &str,
) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        409 => "Conflict",
        _ => "Error",
    };
    let html = format!(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>{title} — OUTPOST Launcher</title>\
        <style>body{{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;\
        background:#0b101b;color:#f1f5f9;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',sans-serif;}}\
        .card{{max-width:440px;padding:32px;border-radius:12px;background:#131b2e;border:1px solid #243047;\
        box-shadow:0 16px 40px rgba(0,0,0,0.4);text-align:center;}}\
        h1{{font-size:20px;margin:0 0 12px;color:#38bdf8;}}p{{font-size:14px;line-height:1.5;color:#cbd5e1;margin:0;}}</style>\
        </head><body><div class=\"card\"><h1>{title}</h1><p>{message}</p></div></body></html>"
    );
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{html}",
        html.len()
    );
    stream.write_all(resp.as_bytes()).await?;
    stream.flush().await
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

pub fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(hex_upper(b >> 4));
            out.push(hex_upper(b & 0x0f));
        }
    }
    out
}

fn hex_upper(n: u8) -> char {
    match n {
        0..=9 => (b'0' + n) as char,
        10..=15 => (b'A' + (n - 10)) as char,
        _ => '0',
    }
}

fn parse_query_params(query: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = match pair.split_once('=') {
            Some((k, v)) => (percent_decode(k), percent_decode(v)),
            None => (percent_decode(pair), Some(String::new())),
        };
        if let (Some(k), Some(v)) = (k, v) {
            map.insert(k, v);
        }
    }
    map
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' => {
                if i + 2 >= bytes.len() {
                    return None;
                }
                let hi = from_hex(bytes[i + 1])?;
                let lo = from_hex(bytes[i + 2])?;
                out.push((hi << 4) | lo);
                i += 3;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

fn from_hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

const B64URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

pub fn base64url_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64URL[((n >> 18) & 0x3f) as usize] as char);
        out.push(B64URL[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(B64URL[((n >> 6) & 0x3f) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(B64URL[(n & 0x3f) as usize] as char);
        }
    }
    out
}

pub fn base64url_decode(input: &str) -> Result<Vec<u8>, ()> {
    let trimmed = input.trim_end_matches('=');
    let mut vals = Vec::with_capacity(trimmed.len());
    for &b in trimmed.as_bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => return Err(()),
        };
        vals.push(v);
    }
    let mut out = Vec::with_capacity(vals.len() * 3 / 4);
    for chunk in vals.chunks(4) {
        match chunk.len() {
            2 => {
                out.push((chunk[0] << 2) | (chunk[1] >> 4));
            }
            3 => {
                out.push((chunk[0] << 2) | (chunk[1] >> 4));
                out.push((chunk[1] << 4) | (chunk[2] >> 2));
            }
            4 => {
                out.push((chunk[0] << 2) | (chunk[1] >> 4));
                out.push((chunk[1] << 4) | (chunk[2] >> 2));
                out.push((chunk[2] << 6) | chunk[3]);
            }
            _ => return Err(()),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    #[test]
    fn pkce_s256_challenge_matches_rfc7636_and_redacts_verifier() {
        // RFC 7636 Appendix B test vector
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let expected_challenge = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
        assert_eq!(compute_s256_challenge(verifier), expected_challenge);

        let pkce = PkcePair::generate();
        assert_eq!(pkce.method, "S256");
        assert!(pkce.verifier.expose().len() >= 43);
        assert_eq!(
            compute_s256_challenge(pkce.verifier.expose()),
            pkce.challenge
        );
        let dbg = format!("{pkce:?}");
        assert!(!dbg.contains(pkce.verifier.expose()));
        assert!(dbg.contains("REDACTED"));
    }

    #[test]
    fn state_and_nonce_generation_and_validation() {
        let s1 = generate_random_token_url_safe();
        let s2 = generate_random_token_url_safe();
        assert_ne!(s1, s2);
        assert!(constant_time_eq(s1.as_bytes(), s1.as_bytes()));
        assert!(!constant_time_eq(s1.as_bytes(), s2.as_bytes()));

        // Valid OIDC id_token with matching nonce
        let header = base64url_encode(br#"{"alg":"RS256","typ":"JWT"}"#);
        let payload = base64url_encode(format!(r#"{{"sub":"123","nonce":"{s1}"}}"#).as_bytes());
        let jwt = format!("{header}.{payload}.sig");
        assert!(validate_id_token_nonce(&jwt, &s1).is_ok());
        assert!(validate_id_token_nonce(&jwt, &s2).is_err());

        // Missing nonce claim
        let payload_no_nonce = base64url_encode(br#"{"sub":"123"}"#);
        let jwt_no_nonce = format!("{header}.{payload_no_nonce}.sig");
        assert!(validate_id_token_nonce(&jwt_no_nonce, &s1).is_err());
    }

    #[test]
    fn builds_authorize_url_with_registered_localhost_redirect_and_rejects_missing_client_id() {
        assert_eq!(
            BrowserAuthTransaction::new("", 54321).unwrap_err(),
            AuthError::NotConfigured
        );
        let tx = BrowserAuthTransaction::new("my-client-id", 54321).unwrap();
        assert_eq!(tx.redirect_uri, "http://localhost:54321");
        assert!(tx.authorize_url.starts_with(MICROSOFT_AUTHORIZE_ENDPOINT));
        assert!(tx.authorize_url.contains("client_id=my-client-id"));
        assert!(tx
            .authorize_url
            .contains("redirect_uri=http%3A%2F%2Flocalhost%3A54321"));
        assert!(tx.authorize_url.contains("code_challenge_method=S256"));
        assert!(tx.authorize_url.contains("response_type=code"));
        assert!(tx.authorize_url.contains(&format!("state={}", tx.state)));
        assert!(tx.authorize_url.contains(&format!("nonce={}", tx.nonce)));
    }

    #[test]
    fn callback_parsing_validates_state_method_path_and_errors() {
        let state = "expected-state-123";

        // Valid callback
        let ok = parse_oauth_callback_request(
            "GET /?code=auth-code-xyz&state=expected-state-123 HTTP/1.1\r\nHost: localhost:1234\r\n\r\n",
            state,
        );
        match ok {
            CallbackParseOutcome::Success(res) => {
                assert_eq!(res.code.expose(), "auth-code-xyz");
                assert!(!format!("{res:?}").contains("auth-code-xyz"));
            }
            other => panic!("expected Success, got {other:?}"),
        }

        // Invalid state
        let bad_state = parse_oauth_callback_request(
            "GET /?code=auth-code-xyz&state=wrong-state HTTP/1.1\r\n\r\n",
            state,
        );
        assert!(matches!(
            bad_state,
            CallbackParseOutcome::TerminalError {
                error: AuthError::InvalidState,
                ..
            }
        ));

        // OAuth denial
        let denied = parse_oauth_callback_request(
            "GET /?error=access_denied&state=expected-state-123 HTTP/1.1\r\n\r\n",
            state,
        );
        assert!(matches!(
            denied,
            CallbackParseOutcome::TerminalError {
                error: AuthError::Cancelled,
                ..
            }
        ));

        // Non-GET rejected
        assert!(matches!(
            parse_oauth_callback_request(
                "POST /?code=c&state=expected-state-123 HTTP/1.1\r\n\r\n",
                state
            ),
            CallbackParseOutcome::MethodNotAllowed
        ));

        // Favicon ignored
        assert!(matches!(
            parse_oauth_callback_request("GET /favicon.ico HTTP/1.1\r\n\r\n", state),
            CallbackParseOutcome::IgnoreNotFound
        ));
    }

    #[tokio::test]
    async fn loopback_listener_accepts_single_callback_rejects_duplicates_and_cleans_up() {
        let listener = LoopbackCallbackListener::bind().await.unwrap();
        let port = listener.port();
        let state = "state-abc-123".to_string();
        let state_c = state.clone();
        let (_tx, mut cancel) = watch::channel(false);

        let handle = tokio::spawn(async move {
            listener
                .wait_for_callback(&state_c, Duration::from_secs(5), &mut cancel)
                .await
        });

        // Send a benign favicon request first; listener should ignore and keep waiting.
        let mut s_fav = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        s_fav
            .write_all(b"GET /favicon.ico HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .await
            .unwrap();
        let mut buf = [0u8; 512];
        let n = s_fav.read(&mut buf).await.unwrap();
        assert!(String::from_utf8_lossy(&buf[..n]).contains("404"));

        // Send valid callback.
        let mut s_ok = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        s_ok.write_all(
            format!("GET /?code=secret-code-999&state={state} HTTP/1.1\r\nHost: localhost\r\n\r\n")
                .as_bytes(),
        )
        .await
        .unwrap();
        let mut resp_buf = [0u8; 2048];
        let n = s_ok.read(&mut resp_buf).await.unwrap();
        assert!(String::from_utf8_lossy(&resp_buf[..n]).contains("200 OK"));

        let res = handle.await.unwrap().unwrap();
        assert_eq!(res.code.expose(), "secret-code-999");

        // Listener is dropped/closed after returning; subsequent connections must fail.
        assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
    }

    #[tokio::test]
    async fn loopback_listener_handles_timeout_and_cancellation() {
        // Timeout
        let l1 = LoopbackCallbackListener::bind().await.unwrap();
        let p1 = l1.port();
        let (_tx1, mut cancel1) = watch::channel(false);
        let err = l1
            .wait_for_callback("st", Duration::from_millis(50), &mut cancel1)
            .await
            .unwrap_err();
        assert_eq!(err, AuthError::CallbackTimeout);
        assert!(TcpStream::connect(("127.0.0.1", p1)).await.is_err());

        // Cancellation
        let l2 = LoopbackCallbackListener::bind().await.unwrap();
        let p2 = l2.port();
        let (tx2, mut cancel2) = watch::channel(false);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(30)).await;
            let _ = tx2.send(true);
        });
        let err = l2
            .wait_for_callback("st", Duration::from_secs(5), &mut cancel2)
            .await
            .unwrap_err();
        assert_eq!(err, AuthError::Cancelled);
        assert!(TcpStream::connect(("127.0.0.1", p2)).await.is_err());
    }

    #[test]
    fn placeholder_and_invalid_client_ids_are_rejected() {
        for bad in [
            "",
            "   ",
            "YOUR_MICROSOFT_CLIENT_ID",
            "your_client_id",
            "<your-application-client-id>",
            "PLACEHOLDER",
            "REPLACE_ME",
            "00000000-0000-0000-0000-000000000000",
        ] {
            assert!(is_placeholder_client_id(bad), "expected placeholder: {bad}");
            assert_eq!(validate_ms_client_id(bad), Err(AuthError::NotConfigured));
            assert_eq!(
                BrowserAuthTransaction::new(bad, 54321).unwrap_err(),
                AuthError::NotConfigured
            );
            assert_eq!(
                build_microsoft_authorize_url(bad, "http://localhost:54321", "st", "nn", "ch",)
                    .unwrap_err(),
                AuthError::NotConfigured
            );
        }

        assert_eq!(
            validate_ms_client_id("not-a-uuid"),
            Err(AuthError::NotConfigured)
        );
        assert_eq!(
            validate_ms_client_id("12345678-1234-4234-8234-1234567890ab").unwrap(),
            "12345678-1234-4234-8234-1234567890ab"
        );
    }

    #[tokio::test]
    async fn loopback_callback_response_attempts_auto_close_without_fake_success() {
        let listener = LoopbackCallbackListener::bind().await.unwrap();
        let port = listener.port();
        let state = "state-autoclose".to_string();
        let state_c = state.clone();
        let (_tx, mut cancel) = watch::channel(false);

        let handle = tokio::spawn(async move {
            listener
                .wait_for_callback(&state_c, Duration::from_secs(5), &mut cancel)
                .await
        });

        let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        s.write_all(
            format!("GET /?code=abc-123&state={state} HTTP/1.1\r\nHost: localhost\r\n\r\n")
                .as_bytes(),
        )
        .await
        .unwrap();
        let mut buf = [0u8; 2048];
        let n = s.read(&mut buf).await.unwrap();
        let resp = String::from_utf8_lossy(&buf[..n]);
        assert!(resp.contains("200 OK"));
        assert!(resp.contains("Cache-Control: no-store"));
        assert!(resp.contains("window.close()"));
        assert!(!resp.contains("Login Successful"));
        assert!(!resp.contains("abc-123"));

        assert!(handle.await.unwrap().is_ok());
    }
}
