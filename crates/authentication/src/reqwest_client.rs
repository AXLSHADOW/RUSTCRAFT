//! Production HTTPS transport powered by `reqwest` + `rustls-tls`.
//!
//! Security properties:
//! - Strictly HTTPS-only (no plaintext HTTP fallback).
//! - Standard rustls certificate-chain, hostname, and WebPKI root validation.
//! - Automatic redirects disabled (`Policy::none()`) and explicit redirect rejection.
//! - Streaming response-body cap (`MAX_AUTH_RESPONSE_BYTES` = 128 KiB) enforced before buffering.
//! - Connect timeout, request timeout, and cooperative cancellation via `tokio::sync::watch`.
//! - No tokens, `Authorization` headers, or raw bodies ever appear in `Debug` or error output.

use std::fmt;
use std::time::Duration;

use reqwest::{redirect, Client, Method};
use tokio::sync::watch;

use crate::credential_storage::zeroize_bytes;
use crate::http_client::{
    reject_redirect_status, validate_https_endpoint, AsyncHttpClient, HttpFuture, HttpRequest,
    HttpResponse, DEFAULT_AUTH_HTTP_TIMEOUT,
};
use crate::microsoft_device::AuthError;
use crate::xbox_services::MAX_AUTH_RESPONSE_BYTES;

/// Default TCP/TLS connection timeout for production authentication requests.
pub const DEFAULT_AUTH_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Production HTTPS client wrapping a shared reusable `reqwest::Client` configured with `rustls`.
#[derive(Clone)]
pub struct ReqwestHttpClient {
    client: Client,
    max_body_bytes: usize,
    connect_timeout: Duration,
    request_timeout: Duration,
}

impl fmt::Debug for ReqwestHttpClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReqwestHttpClient")
            .field("tls", &"rustls-webpki-roots")
            .field("https_only", &true)
            .field("redirects", &"disabled")
            .field("max_body_bytes", &self.max_body_bytes)
            .field("connect_timeout", &self.connect_timeout)
            .field("request_timeout", &self.request_timeout)
            .finish()
    }
}

impl ReqwestHttpClient {
    /// Builds a production HTTPS client using default rustls WebPKI root validation,
    /// disabled redirects, and bounded timeouts/response sizes.
    pub fn new() -> Result<Self, AuthError> {
        Self::with_limits(
            MAX_AUTH_RESPONSE_BYTES,
            DEFAULT_AUTH_CONNECT_TIMEOUT,
            DEFAULT_AUTH_HTTP_TIMEOUT,
        )
    }

    /// Builds a production HTTPS client with explicit bounded limits.
    pub fn with_limits(
        max_body_bytes: usize,
        connect_timeout: Duration,
        request_timeout: Duration,
    ) -> Result<Self, AuthError> {
        let client = Client::builder()
            .use_rustls_tls()
            .https_only(true)
            .redirect(redirect::Policy::none())
            .connect_timeout(connect_timeout)
            .timeout(request_timeout)
            .build()
            .map_err(|err| {
                AuthError::Network(format!("failed to initialize rustls HTTPS client: {err}"))
            })?;
        Ok(Self {
            client,
            max_body_bytes: max_body_bytes.max(1),
            connect_timeout,
            request_timeout,
        })
    }

    pub fn max_body_bytes(&self) -> usize {
        self.max_body_bytes
    }
}

fn classify_reqwest_error(err: reqwest::Error) -> AuthError {
    if err.is_timeout() {
        return AuthError::Network("authentication HTTPS request timed out".into());
    }
    if err.is_connect() {
        return AuthError::Network(
            "authentication HTTPS connection or TLS handshake failed".into(),
        );
    }
    if err.is_redirect() {
        return AuthError::Network("unexpected HTTP redirect rejected for security".into());
    }
    // Strip URL/query parameters so sensitive values can never enter error strings.
    let scrubbed = err.without_url();
    AuthError::Network(format!("authentication HTTPS error: {scrubbed}"))
}

impl AsyncHttpClient for ReqwestHttpClient {
    fn execute<'a>(
        &'a self,
        req: HttpRequest,
        timeout: Duration,
        cancel: &'a mut watch::Receiver<bool>,
    ) -> HttpFuture<'a> {
        let client = self.client.clone();
        let max_bytes = self.max_body_bytes;
        let effective_timeout = timeout.min(self.request_timeout);

        Box::pin(async move {
            validate_https_endpoint(&req.url)?;

            let method = match req.method {
                "GET" => Method::GET,
                "POST" => Method::POST,
                other => {
                    return Err(AuthError::InvalidResponse(format!(
                        "unsupported authentication HTTP method: {other}"
                    )));
                }
            };

            let mut builder = client
                .request(method, &req.url)
                .header(reqwest::header::CONTENT_TYPE, req.content_type);
            if let Some(bearer) = req.bearer_token {
                builder = builder.bearer_auth(bearer);
            }
            if !req.body.is_empty() {
                builder = builder.body(req.body);
            }

            let fut = async move {
                let mut resp = builder.send().await.map_err(classify_reqwest_error)?;
                let status = resp.status().as_u16();
                reject_redirect_status(status)?;

                if let Some(declared) = resp.content_length() {
                    if declared > max_bytes as u64 {
                        return Err(AuthError::InvalidResponse(format!(
                            "HTTP response Content-Length {declared} exceeds max {max_bytes} bytes"
                        )));
                    }
                }

                let mut buf = Vec::with_capacity(4096.min(max_bytes));
                while let Some(chunk) = resp.chunk().await.map_err(classify_reqwest_error)? {
                    if buf.len().saturating_add(chunk.len()) > max_bytes {
                        zeroize_bytes(&mut buf);
                        return Err(AuthError::InvalidResponse(
                            "HTTP response exceeded streaming size limit".into(),
                        ));
                    }
                    buf.extend_from_slice(&chunk);
                }

                let body = String::from_utf8(buf).map_err(|err| {
                    // Zeroize the actual underlying buffer in place (no copy).
                    let mut raw = err.into_bytes();
                    zeroize_bytes(&mut raw);
                    AuthError::InvalidResponse("HTTP response body is not valid UTF-8".into())
                })?;

                Ok(HttpResponse { status, body })
            };

            tokio::select! {
                biased;
                _ = wait_cancel(cancel) => Err(AuthError::Cancelled),
                res = tokio::time::timeout(effective_timeout, fut) => {
                    match res {
                        Ok(inner) => inner,
                        Err(_) => Err(AuthError::Network(
                            "authentication HTTPS request timed out".into(),
                        )),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reqwest_client_initializes_with_safe_defaults_and_redacted_debug() {
        let client = ReqwestHttpClient::new().unwrap();
        let dbg = format!("{client:?}");
        assert!(dbg.contains("rustls-webpki-roots"));
        assert!(dbg.contains("https_only: true"));
        assert!(dbg.contains("disabled"));
        assert_eq!(client.max_body_bytes(), MAX_AUTH_RESPONSE_BYTES);
    }

    #[tokio::test]
    async fn rejects_plaintext_http_and_honors_cancellation() {
        let client = ReqwestHttpClient::new().unwrap();
        let (tx, mut cancel) = watch::channel(false);

        let err = client
            .execute(
                HttpRequest {
                    method: "GET",
                    url: "http://example.com/auth".into(),
                    content_type: "application/json",
                    bearer_token: Some("secret-bearer".into()),
                    body: String::new(),
                },
                Duration::from_secs(2),
                &mut cancel,
            )
            .await
            .unwrap_err();
        assert!(matches!(err, AuthError::InvalidResponse(_)));
        assert!(!err.to_string().contains("secret-bearer"));

        tx.send(true).unwrap();
        let err = client
            .execute(
                HttpRequest {
                    method: "GET",
                    url: "https://127.0.0.1:1/never".into(),
                    content_type: "application/json",
                    bearer_token: None,
                    body: String::new(),
                },
                Duration::from_secs(5),
                &mut cancel,
            )
            .await
            .unwrap_err();
        assert_eq!(err, AuthError::Cancelled);
    }

    #[tokio::test]
    async fn rejects_unsupported_http_methods_before_sending() {
        let client = ReqwestHttpClient::new().unwrap();
        let (_tx, mut cancel) = watch::channel(false);
        let err = client
            .execute(
                HttpRequest {
                    method: "DELETE",
                    url: "https://127.0.0.1:1/never".into(),
                    content_type: "application/json",
                    bearer_token: None,
                    body: String::new(),
                },
                Duration::from_secs(2),
                &mut cancel,
            )
            .await
            .unwrap_err();
        assert!(matches!(err, AuthError::InvalidResponse(_)));
    }

    mod local_tls {
        use super::*;
        use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair};
        use rustls_pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
        use std::sync::Arc;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;
        use tokio_rustls::TlsAcceptor;

        struct TestCa {
            cert_der: CertificateDer<'static>,
            issuer: Issuer<'static, KeyPair>,
        }

        fn make_test_ca(cn: &str) -> TestCa {
            let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
            params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
            params.distinguished_name.push(DnType::CommonName, cn);
            let key = KeyPair::generate().unwrap();
            let cert = params.self_signed(&key).unwrap();
            let cert_der = CertificateDer::from(cert.der().to_vec());
            let issuer = Issuer::new(params, key);
            TestCa { cert_der, issuer }
        }

        fn sign_leaf(
            ca: &TestCa,
            san: &str,
            expired: bool,
        ) -> (CertificateDer<'static>, PrivateKeyDer<'static>) {
            let mut params = CertificateParams::new(vec![san.to_owned()]).unwrap();
            if expired {
                params.not_before = rcgen::date_time_ymd(2020, 1, 1);
                params.not_after = rcgen::date_time_ymd(2020, 1, 2);
            }
            let key = KeyPair::generate().unwrap();
            let cert = params.signed_by(&key, &ca.issuer).unwrap();
            let cert_der = CertificateDer::from(cert.der().to_vec());
            let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
            (cert_der, key_der)
        }

        fn build_test_client_trusting(
            ca_der: &CertificateDer<'static>,
            max_body_bytes: usize,
            timeout: Duration,
        ) -> ReqwestHttpClient {
            let reqwest_ca = reqwest::Certificate::from_der(ca_der.as_ref()).unwrap();
            let client = Client::builder()
                .use_rustls_tls()
                .tls_built_in_root_certs(false)
                .add_root_certificate(reqwest_ca)
                .https_only(true)
                .redirect(redirect::Policy::none())
                .connect_timeout(timeout)
                .timeout(timeout)
                .build()
                .unwrap();
            ReqwestHttpClient {
                client,
                max_body_bytes,
                connect_timeout: timeout,
                request_timeout: timeout,
            }
        }

        async fn spawn_tls_server(
            leaf_cert: CertificateDer<'static>,
            leaf_key: PrivateKeyDer<'static>,
            raw_response: Vec<u8>,
            chunk_delay: Option<Duration>,
        ) -> u16 {
            let _ = rustls::crypto::ring::default_provider().install_default();
            let cfg = rustls::ServerConfig::builder()
                .with_no_client_auth()
                .with_single_cert(vec![leaf_cert], leaf_key)
                .unwrap();
            let acceptor = TlsAcceptor::from(Arc::new(cfg));
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            tokio::spawn(async move {
                if let Ok((tcp, _)) = listener.accept().await {
                    if let Ok(mut tls) = acceptor.accept(tcp).await {
                        let mut req_buf = [0u8; 4096];
                        let _ = tls.read(&mut req_buf).await;
                        if let Some(delay) = chunk_delay {
                            for chunk in raw_response.chunks(64) {
                                if tls.write_all(chunk).await.is_err() {
                                    break;
                                }
                                let _ = tls.flush().await;
                                tokio::time::sleep(delay).await;
                            }
                        } else {
                            let _ = tls.write_all(&raw_response).await;
                            let _ = tls.flush().await;
                        }
                        let _ = tls.shutdown().await;
                    }
                }
            });
            port
        }

        #[tokio::test]
        async fn trusted_test_ca_https_succeeds_and_untrusted_ca_fails() {
            let ca = make_test_ca("OUTPOST Test CA");
            let other_ca = make_test_ca("Untrusted CA");
            let (cert, key) = sign_leaf(&ca, "localhost", false);
            let body = r#"{"ok":true}"#;
            let raw = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let port = spawn_tls_server(cert.clone(), key, raw.into_bytes(), None).await;
            let (_tx, mut cancel) = watch::channel(false);

            let trusted_client =
                build_test_client_trusting(&ca.cert_der, 4096, Duration::from_secs(5));
            let resp = trusted_client
                .execute(
                    HttpRequest {
                        method: "GET",
                        url: format!("https://localhost:{port}/ok"),
                        content_type: "application/json",
                        bearer_token: Some("secret-tok".into()),
                        body: String::new(),
                    },
                    Duration::from_secs(5),
                    &mut cancel,
                )
                .await
                .unwrap();
            assert_eq!(resp.status, 200);
            assert_eq!(resp.body, body);

            // Second server with same CA but client trusts a DIFFERENT CA -> rejected.
            let (cert2, key2) = sign_leaf(&ca, "localhost", false);
            let port2 = spawn_tls_server(
                cert2,
                key2,
                b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".to_vec(),
                None,
            )
            .await;
            let untrusted_client =
                build_test_client_trusting(&other_ca.cert_der, 4096, Duration::from_secs(5));
            let err = untrusted_client
                .execute(
                    HttpRequest {
                        method: "GET",
                        url: format!("https://localhost:{port2}/ok"),
                        content_type: "application/json",
                        bearer_token: Some("never-leak".into()),
                        body: String::new(),
                    },
                    Duration::from_secs(5),
                    &mut cancel,
                )
                .await
                .unwrap_err();
            assert!(!err.to_string().contains("never-leak"));
        }

        #[tokio::test]
        async fn rejects_hostname_mismatch_expired_cert_and_tls_handshake_failure() {
            let ca = make_test_ca("OUTPOST Test CA");
            let client = build_test_client_trusting(&ca.cert_der, 4096, Duration::from_secs(5));
            let (_tx, mut cancel) = watch::channel(false);

            // Hostname mismatch
            let (wrong_cert, wrong_key) = sign_leaf(&ca, "wrong.example.test", false);
            let port_mismatch = spawn_tls_server(
                wrong_cert,
                wrong_key,
                b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".to_vec(),
                None,
            )
            .await;
            assert!(client
                .execute(
                    HttpRequest {
                        method: "GET",
                        url: format!("https://localhost:{port_mismatch}/"),
                        content_type: "application/json",
                        bearer_token: None,
                        body: String::new(),
                    },
                    Duration::from_secs(5),
                    &mut cancel,
                )
                .await
                .is_err());

            // Expired certificate
            let (exp_cert, exp_key) = sign_leaf(&ca, "localhost", true);
            let port_exp = spawn_tls_server(
                exp_cert,
                exp_key,
                b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".to_vec(),
                None,
            )
            .await;
            assert!(client
                .execute(
                    HttpRequest {
                        method: "GET",
                        url: format!("https://localhost:{port_exp}/"),
                        content_type: "application/json",
                        bearer_token: None,
                        body: String::new(),
                    },
                    Duration::from_secs(5),
                    &mut cancel,
                )
                .await
                .is_err());

            // Raw non-TLS server -> handshake failure
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let raw_port = listener.local_addr().unwrap().port();
            tokio::spawn(async move {
                if let Ok((mut s, _)) = listener.accept().await {
                    let _ = s.write_all(b"NOT TLS").await;
                }
            });
            assert!(client
                .execute(
                    HttpRequest {
                        method: "GET",
                        url: format!("https://localhost:{raw_port}/"),
                        content_type: "application/json",
                        bearer_token: None,
                        body: String::new(),
                    },
                    Duration::from_secs(5),
                    &mut cancel,
                )
                .await
                .is_err());
        }

        #[tokio::test]
        async fn rejects_https_redirect_oversized_chunked_timeout_and_stream_cancel() {
            let ca = make_test_ca("OUTPOST Test CA");
            let client = build_test_client_trusting(&ca.cert_der, 128, Duration::from_secs(2));
            let (_tx, mut cancel) = watch::channel(false);

            // Cross-origin 307 redirect rejected
            let (c1, k1) = sign_leaf(&ca, "localhost", false);
            let redir_port = spawn_tls_server(
                c1,
                k1,
                b"HTTP/1.1 307 Temporary Redirect\r\nLocation: https://evil.example/steal\r\nContent-Length: 0\r\n\r\n".to_vec(),
                None,
            )
            .await;
            let err = client
                .execute(
                    HttpRequest {
                        method: "POST",
                        url: format!("https://localhost:{redir_port}/login"),
                        content_type: "application/json",
                        bearer_token: Some("top-secret-bearer".into()),
                        body: "{}".into(),
                    },
                    Duration::from_secs(2),
                    &mut cancel,
                )
                .await
                .unwrap_err();
            assert!(!err.to_string().contains("top-secret-bearer"));
            assert!(err.to_string().contains("redirect"));

            // Oversized chunked HTTPS response rejected while streaming
            let (c2, k2) = sign_leaf(&ca, "localhost", false);
            let big = "a".repeat(256);
            let chunked = format!(
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{big}\r\n0\r\n\r\n",
                big.len()
            );
            let chunk_port = spawn_tls_server(c2, k2, chunked.into_bytes(), None).await;
            let err = client
                .execute(
                    HttpRequest {
                        method: "GET",
                        url: format!("https://localhost:{chunk_port}/big"),
                        content_type: "application/json",
                        bearer_token: None,
                        body: String::new(),
                    },
                    Duration::from_secs(2),
                    &mut cancel,
                )
                .await
                .unwrap_err();
            assert!(matches!(err, AuthError::InvalidResponse(_)));

            // Slow streaming response times out
            let (c3, k3) = sign_leaf(&ca, "localhost", false);
            let slow_client =
                build_test_client_trusting(&ca.cert_der, 4096, Duration::from_millis(120));
            let slow_body = "s".repeat(512);
            let slow_resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{slow_body}",
                slow_body.len()
            );
            let slow_port = spawn_tls_server(
                c3,
                k3,
                slow_resp.into_bytes(),
                Some(Duration::from_millis(80)),
            )
            .await;
            let err = slow_client
                .execute(
                    HttpRequest {
                        method: "GET",
                        url: format!("https://localhost:{slow_port}/slow"),
                        content_type: "application/json",
                        bearer_token: None,
                        body: String::new(),
                    },
                    Duration::from_millis(120),
                    &mut cancel,
                )
                .await
                .unwrap_err();
            assert!(err.to_string().contains("timed out"));

            // Cancellation during response streaming
            let (c4, k4) = sign_leaf(&ca, "localhost", false);
            let cancel_client =
                build_test_client_trusting(&ca.cert_der, 4096, Duration::from_secs(5));
            let cancel_resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{slow_body}",
                slow_body.len()
            );
            let cancel_port = spawn_tls_server(
                c4,
                k4,
                cancel_resp.into_bytes(),
                Some(Duration::from_millis(80)),
            )
            .await;
            let (cancel_tx, mut cancel_rx) = watch::channel(false);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(50)).await;
                let _ = cancel_tx.send(true);
            });
            let err = cancel_client
                .execute(
                    HttpRequest {
                        method: "GET",
                        url: format!("https://localhost:{cancel_port}/stream"),
                        content_type: "application/json",
                        bearer_token: None,
                        body: String::new(),
                    },
                    Duration::from_secs(5),
                    &mut cancel_rx,
                )
                .await
                .unwrap_err();
            assert_eq!(err, AuthError::Cancelled);
        }
    }
}
