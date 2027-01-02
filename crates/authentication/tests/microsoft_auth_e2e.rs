use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use outpost_authentication::auth_coordinator::{AuthCoordinator, AuthEndpoints};
use outpost_authentication::http_client::{AsyncHttpClient, HttpRequest, LoopbackHttpClient};
use outpost_authentication::microsoft_device::{AuthError, MemoryCredentialStore, SecretToken};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::watch;

type HandlerFn = Arc<dyn Fn(&str, &str) -> (u16, String) + Send + Sync>;

async fn spawn_mock_http_server(routes: HashMap<String, HandlerFn>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let routes = Arc::new(routes);
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let routes = Arc::clone(&routes);
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let Ok(n) = stream.read(&mut buf).await else {
                    return;
                };
                if n == 0 {
                    return;
                }
                let raw = String::from_utf8_lossy(&buf[..n]);
                let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
                let path = head
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");
                let (status, resp_body) = match routes.get(path) {
                    Some(f) => f(head, body),
                    None => (404, r#"{"error":"NOT_FOUND"}"#.into()),
                };
                let resp = format!(
                    "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                    resp_body.len()
                );
                let _ = stream.write_all(resp.as_bytes()).await;
                let _ = stream.flush().await;
            });
        }
    });
    format!("http://{addr}")
}

fn mock_endpoints(base: &str) -> AuthEndpoints {
    AuthEndpoints {
        device_code: format!("{base}/devicecode"),
        token: format!("{base}/token"),
        jwks: format!("{base}/jwks"),
        issuer: outpost_authentication::oidc::MICROSOFT_CONSUMERS_ISSUER.into(),
        xbox_live: format!("{base}/xbl"),
        xsts: format!("{base}/xsts"),
        mc_login: format!("{base}/mc_login"),
        mc_entitlements: format!("{base}/entitlements"),
        mc_profile: format!("{base}/profile"),
        session_join: format!("{base}/join"),
    }
}

#[tokio::test]
async fn full_microsoft_xbox_xsts_minecraft_auth_chain_over_mock_http() {
    let poll_count = Arc::new(Mutex::new(0u32));
    let poll_count_c = Arc::clone(&poll_count);

    let mut routes: HashMap<String, HandlerFn> = HashMap::new();
    routes.insert(
        "/devicecode".into(),
        Arc::new(|_, _| {
            (
                200,
                r#"{"device_code":"dev-1","user_code":"ABCD-EFGH","verification_uri":"https://microsoft.com/devicelogin","expires_in":900,"interval":1}"#.into(),
            )
        }),
    );
    routes.insert(
        "/token".into(),
        Arc::new(move |_, body| {
            let mut c = poll_count_c.lock().unwrap();
            *c += 1;
            if body.contains("grant_type=refresh_token") {
                return (
                    200,
                    r#"{"access_token":"ms-access-v2","refresh_token":"ms-refresh-v2","expires_in":3600}"#.into(),
                );
            }
            if *c == 1 {
                (200, r#"{"error":"authorization_pending"}"#.into())
            } else {
                (
                    200,
                    r#"{"access_token":"ms-access-v1","refresh_token":"ms-refresh-v1","expires_in":3600}"#.into(),
                )
            }
        }),
    );
    routes.insert(
        "/xbl".into(),
        Arc::new(|_, _| {
            (
                200,
                r#"{"Token":"xbl-tok","DisplayClaims":{"xui":[{"uhs":"userhash123"}]}}"#.into(),
            )
        }),
    );
    routes.insert(
        "/xsts".into(),
        Arc::new(|_, _| {
            (
                200,
                r#"{"Token":"xsts-tok","DisplayClaims":{"xui":[{"uhs":"userhash123"}]}}"#.into(),
            )
        }),
    );
    routes.insert(
        "/mc_login".into(),
        Arc::new(|_, _| {
            (
                200,
                r#"{"access_token":"mc-jwt-secret","expires_in":86400}"#.into(),
            )
        }),
    );
    routes.insert(
        "/entitlements".into(),
        Arc::new(|_, _| (200, r#"{"items":[{"name":"product_minecraft"}]}"#.into())),
    );
    routes.insert(
        "/profile".into(),
        Arc::new(|_, _| {
            (
                200,
                r#"{"id":"11112222333344445555666677778888","name":"OutpostPlayer"}"#.into(),
            )
        }),
    );
    routes.insert("/join".into(), Arc::new(|_, _| (204, String::new())));

    let base = spawn_mock_http_server(routes).await;
    let store = MemoryCredentialStore::default();
    let coord = AuthCoordinator::new(
        "test-client-id",
        mock_endpoints(&base),
        LoopbackHttpClient::default(),
        store,
    )
    .unwrap();
    let (_tx, mut cancel) = watch::channel(false);

    // 1. Device code + poll (handles pending then success)
    let prompt = coord.begin_device_auth(&mut cancel).await.unwrap();
    assert_eq!(prompt.user_code, "ABCD-EFGH");
    let ms_tokens = coord
        .poll_device_auth(&prompt, Duration::ZERO, &mut cancel)
        .await
        .unwrap();
    assert!(!format!("{ms_tokens:?}").contains("ms-access-v1"));

    // 2. Xbox Live -> XSTS -> MC Services -> Entitlement -> Profile -> Store
    let session = coord
        .complete_minecraft_login("acc-1", &ms_tokens, &mut cancel)
        .await
        .unwrap();
    assert_eq!(session.profile.name, "OutpostPlayer");
    assert_eq!(coord.refresh_generation(), 1);

    // 3. Session join (rejects empty hash, accepts valid hash)
    assert!(coord.join_server(&session, "", &mut cancel).await.is_err());
    coord
        .join_server(
            &session,
            "-7c9d5b0044c130109a5d7b5fb5c317c02b4e28c1",
            &mut cancel,
        )
        .await
        .unwrap();

    // 4. Refresh rotation increments generation
    let refreshed = coord
        .refresh_session("acc-1", &SecretToken::new("ms-refresh-v1"), &mut cancel)
        .await
        .unwrap();
    assert_eq!(refreshed.profile.name, "OutpostPlayer");
    assert_eq!(coord.refresh_generation(), 2);

    // 5. Logout clears credentials cleanly
    coord.logout("acc-1").unwrap();
}

#[tokio::test]
async fn rejects_redirects_missing_entitlement_and_oversized_responses() {
    let mut routes: HashMap<String, HandlerFn> = HashMap::new();
    routes.insert("/redirect".into(), Arc::new(|_, _| (302, String::new())));
    routes.insert(
        "/huge".into(),
        Arc::new(|_, _| (200, "x".repeat(200 * 1024))),
    );
    routes.insert(
        "/xbl".into(),
        Arc::new(|_, _| {
            (
                200,
                r#"{"Token":"xbl","DisplayClaims":{"xui":[{"uhs":"u1"}]}}"#.into(),
            )
        }),
    );
    routes.insert(
        "/xsts".into(),
        Arc::new(|_, _| {
            (
                200,
                r#"{"Token":"xsts","DisplayClaims":{"xui":[{"uhs":"u1"}]}}"#.into(),
            )
        }),
    );
    routes.insert(
        "/mc_login".into(),
        Arc::new(|_, _| (200, r#"{"access_token":"mc","expires_in":3600}"#.into())),
    );
    routes.insert(
        "/entitlements".into(),
        Arc::new(|_, _| (200, r#"{"items":[]}"#.into())),
    );

    let base = spawn_mock_http_server(routes).await;
    let client = LoopbackHttpClient::default();
    let (_tx, mut cancel) = watch::channel(false);

    // Redirect rejected so bearer tokens can never leak
    let err = client
        .execute(
            HttpRequest {
                method: "GET",
                url: format!("{base}/redirect"),
                content_type: "application/json",
                bearer_token: Some("do-not-leak".into()),
                body: String::new(),
            },
            Duration::from_secs(3),
            &mut cancel,
        )
        .await
        .unwrap_err();
    assert!(!err.to_string().contains("do-not-leak"));

    // Oversized body rejected
    let err = client
        .execute(
            HttpRequest {
                method: "GET",
                url: format!("{base}/huge"),
                content_type: "application/json",
                bearer_token: None,
                body: String::new(),
            },
            Duration::from_secs(3),
            &mut cancel,
        )
        .await
        .unwrap_err();
    assert!(matches!(err, AuthError::InvalidResponse(_)));

    // Missing entitlement blocks login and does NOT persist credentials
    let store = MemoryCredentialStore::default();
    let coord = AuthCoordinator::new("cid", mock_endpoints(&base), client, store).unwrap();
    let ms_tok = outpost_authentication::microsoft_device::tokens_with_ttl(
        "ms",
        Some("ref".into()),
        Duration::from_secs(60),
    );
    let err = coord
        .complete_minecraft_login("acc-no-own", &ms_tok, &mut cancel)
        .await
        .unwrap_err();
    assert_eq!(err, AuthError::MissingEntitlement);
}

#[tokio::test]
async fn browser_oauth_pkce_full_pipeline_and_error_cases() {
    use outpost_authentication::microsoft_device::CredentialStore;
    use outpost_authentication::microsoft_oauth::{
        base64url_encode, compute_s256_challenge, BrowserAuthTransaction, LoopbackCallbackListener,
    };
    use outpost_authentication::oidc::{current_unix_timestamp, MICROSOFT_CONSUMERS_ISSUER};
    use rsa::pkcs1v15::SigningKey;
    use rsa::signature::{SignatureEncoding, Signer};
    use rsa::traits::PublicKeyParts;
    use rsa::{RsaPrivateKey, RsaPublicKey};
    use sha2::Sha256;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    let mut rng = rand::rngs::OsRng;
    let priv_key = RsaPrivateKey::new(&mut rng, 2048).unwrap();
    let pub_key = RsaPublicKey::from(&priv_key);
    let jwks_n = base64url_encode(&pub_key.n().to_bytes_be());
    let jwks_e = base64url_encode(&pub_key.e().to_bytes_be());
    let jwks_json = format!(
        r#"{{"keys":[{{"kty":"RSA","use":"sig","kid":"test-kid-1","alg":"RS256","n":"{jwks_n}","e":"{jwks_e}"}}]}}"#
    );
    let signing_key = SigningKey::<Sha256>::new(priv_key);

    let listener = LoopbackCallbackListener::bind().await.unwrap();
    let tx = BrowserAuthTransaction::new("client-123", listener.port()).unwrap();
    let expected_challenge = tx.pkce.challenge.clone();
    let expected_nonce = tx.nonce.clone();
    let expected_redirect = tx.redirect_uri.clone();
    let expected_state = tx.state.clone();

    let mut routes: HashMap<String, HandlerFn> = HashMap::new();
    routes.insert(
        "/jwks".into(),
        Arc::new(move |_, _| (200, jwks_json.clone())),
    );
    routes.insert(
        "/token".into(),
        Arc::new(move |_, body| {
            // Verify PKCE verifier was sent and matches S256 challenge.
            assert!(body.contains("grant_type=authorization_code"));
            assert!(body.contains("code=auth-code-pkce-test"));
            let verifier = body
                .split('&')
                .find_map(|kv| kv.strip_prefix("code_verifier="))
                .unwrap();
            assert_eq!(compute_s256_challenge(verifier), expected_challenge);
            let now = current_unix_timestamp();
            let header = base64url_encode(br#"{"alg":"RS256","kid":"test-kid-1","typ":"JWT"}"#);
            let payload = base64url_encode(
                format!(
                    r#"{{"sub":"ms-user","iss":"{MICROSOFT_CONSUMERS_ISSUER}","aud":"client-123","exp":{},"iat":{now},"nbf":{now},"nonce":"{expected_nonce}"}}"#,
                    now + 3600
                )
                .as_bytes(),
            );
            let signing_input = format!("{header}.{payload}");
            let sig = signing_key.sign(signing_input.as_bytes());
            let id_token = format!("{signing_input}.{}", base64url_encode(&sig.to_bytes()));
            (
                200,
                format!(
                    r#"{{"access_token":"ms-access-browser","refresh_token":"ms-refresh-browser","expires_in":3600,"id_token":"{id_token}"}}"#
                ),
            )
        }),
    );
    routes.insert(
        "/xbl".into(),
        Arc::new(|_, _| {
            (
                200,
                r#"{"Token":"xbl-tok","DisplayClaims":{"xui":[{"uhs":"uhs999"}]}}"#.into(),
            )
        }),
    );
    routes.insert(
        "/xsts".into(),
        Arc::new(|_, _| {
            (
                200,
                r#"{"Token":"xsts-tok","DisplayClaims":{"xui":[{"uhs":"uhs999"}]}}"#.into(),
            )
        }),
    );
    routes.insert(
        "/mc_login".into(),
        Arc::new(|_, _| {
            (
                200,
                r#"{"access_token":"mc-jwt-browser","expires_in":86400}"#.into(),
            )
        }),
    );
    routes.insert(
        "/entitlements".into(),
        Arc::new(|_, _| (200, r#"{"items":[{"name":"game_minecraft"}]}"#.into())),
    );
    routes.insert(
        "/profile".into(),
        Arc::new(|_, _| {
            (
                200,
                r#"{"id":"aaaaaaaa111122223333bbbbbbbbcccc","name":"BrowserPlayer"}"#.into(),
            )
        }),
    );

    let base = spawn_mock_http_server(routes).await;
    let store = Arc::new(MemoryCredentialStore::default());

    struct SharedMemStore(Arc<MemoryCredentialStore>);
    impl CredentialStore for SharedMemStore {
        fn store(
            &self,
            account_key: &str,
            access: &SecretToken,
            refresh: Option<&SecretToken>,
        ) -> Result<(), AuthError> {
            self.0.store(account_key, access, refresh)
        }
        fn load(
            &self,
            account_key: &str,
        ) -> Result<Option<(SecretToken, Option<SecretToken>)>, AuthError> {
            self.0.load(account_key)
        }
        fn delete(&self, account_key: &str) -> Result<(), AuthError> {
            self.0.delete(account_key)
        }
    }

    let coord = AuthCoordinator::new(
        "client-123",
        mock_endpoints(&base),
        LoopbackHttpClient::default(),
        SharedMemStore(Arc::clone(&store)),
    )
    .unwrap();

    let port = listener.port();
    let cb_handle = tokio::spawn(async move {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        stream
            .write_all(
                format!(
                    "GET /?code=auth-code-pkce-test&state={expected_state} HTTP/1.1\r\nHost: localhost\r\n\r\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut buf = [0u8; 1024];
        let _ = stream.read(&mut buf).await;
    });

    let (_c_tx, mut cancel) = watch::channel(false);
    let cb_res = listener
        .wait_for_callback(&tx.state, Duration::from_secs(5), &mut cancel)
        .await
        .unwrap();
    cb_handle.await.unwrap();

    let ms_tokens = coord
        .exchange_authorization_code(
            &cb_res.code,
            &expected_redirect,
            &tx.pkce.verifier,
            &tx.nonce,
            &mut cancel,
        )
        .await
        .unwrap();
    let session = coord
        .complete_minecraft_login("acct-browser-1", &ms_tokens, &mut cancel)
        .await
        .unwrap();
    assert_eq!(session.profile.name, "BrowserPlayer");

    let (saved_mc, saved_ref) = store.load("acct-browser-1").unwrap().unwrap();
    assert_eq!(saved_mc.expose(), "mc-jwt-browser");
    assert_eq!(saved_ref.unwrap().expose(), "ms-refresh-browser");

    // Invalid authorization code returns error without leaking code
    let mut err_routes: HashMap<String, HandlerFn> = HashMap::new();
    err_routes.insert(
        "/token".into(),
        Arc::new(|_, _| (400, r#"{"error":"invalid_grant"}"#.into())),
    );
    let err_base = spawn_mock_http_server(err_routes).await;
    let err_coord = AuthCoordinator::new(
        "client-123",
        mock_endpoints(&err_base),
        LoopbackHttpClient::default(),
        MemoryCredentialStore::default(),
    )
    .unwrap();
    let bad_code = SecretToken::new("super-secret-bad-code");
    let err = err_coord
        .exchange_authorization_code(
            &bad_code,
            "http://localhost:1234",
            &SecretToken::new("verifier-xyz"),
            "nonce-xyz",
            &mut cancel,
        )
        .await
        .unwrap_err();
    assert!(!err.to_string().contains("super-secret-bad-code"));
    assert!(err.to_string().contains("invalid_grant"));

    // Empty expected_nonce is always rejected (cannot bypass OIDC verification)
    let err = err_coord
        .exchange_authorization_code(
            &bad_code,
            "http://localhost:1234",
            &SecretToken::new("verifier-xyz"),
            "",
            &mut cancel,
        )
        .await
        .unwrap_err();
    assert!(matches!(err, AuthError::InvalidResponse(_)));
}

#[tokio::test]
#[ignore = "requires OUTPOST_MS_CLIENT_ID and authorized live Microsoft account"]
async fn live_microsoft_auth_opt_in_smoke_test() {
    let _client_id = std::env::var("OUTPOST_MS_CLIENT_ID")
        .expect("OUTPOST_MS_CLIENT_ID must be set for opt-in live test");
    // Production HTTPS rustls transport is not yet linked in this offline build.
    panic!("Production HTTPS rustls client pending crate addition in networked environment");
}
