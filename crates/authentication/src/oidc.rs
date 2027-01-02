//! Cryptographic OpenID Connect (OIDC) `id_token` verification for Microsoft Entra ID v2.0.
//!
//! Enforces:
//! - Strict 3-segment JWT format and maximum token size.
//! - Algorithm allowlist: `RS256` only (rejects `none`, `HS256`, `RS384`, `ES256`, etc.).
//! - RSASSA-PKCS1-v1_5 + SHA-256 signature verification against Microsoft's JWKS RSA public keys.
//! - Minimum RSA modulus size of 2048 bits.
//! - Exact `iss` (issuer) and `aud` (audience = OUTPOST `client_id`) validation.
//! - `exp` (expiration), `iat` (issued-at), and optional `nbf` (not-before) checks with bounded clock skew.
//! - Constant-time `nonce` validation.
//! - Cached JWKS fetching with rate-limited refresh on unknown `kid` (handles key rotation safely).

use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rsa::pkcs1v15::{Signature, VerifyingKey};
use rsa::signature::Verifier;
use rsa::traits::PublicKeyParts;
use rsa::{BigUint, RsaPublicKey};
use serde::Deserialize;
use sha2::Sha256;
use tokio::sync::{watch, RwLock};

use crate::http_client::{AsyncHttpClient, HttpRequest};
use crate::microsoft_device::AuthError;
use crate::microsoft_oauth::{base64url_decode, constant_time_eq};

/// Official Microsoft Entra ID `/consumers` JWKS discovery endpoint.
pub const MICROSOFT_CONSUMERS_JWKS_ENDPOINT: &str =
    "https://login.microsoftonline.com/consumers/discovery/v2.0/keys";

/// Official Microsoft Entra ID `/consumers` issuer (personal Microsoft accounts tenant).
pub const MICROSOFT_CONSUMERS_ISSUER: &str =
    "https://login.microsoftonline.com/9188040d-6c67-4c5b-b112-36a304b66dad/v2.0";

/// Maximum clock skew tolerated for `exp`, `iat`, and `nbf` claim validation (seconds).
pub const DEFAULT_CLOCK_SKEW_SECS: i64 = 60;
/// Maximum allowed `id_token` byte length.
pub const MAX_ID_TOKEN_BYTES: usize = 32 * 1024;
/// Maximum number of RSA keys accepted from a single JWKS document.
pub const MAX_JWKS_KEYS: usize = 32;
/// Minimum accepted RSA key size in bits.
pub const MIN_RSA_KEY_BITS: usize = 2048;
/// Default JWKS in-memory cache TTL.
pub const DEFAULT_JWKS_TTL: Duration = Duration::from_secs(3600);
/// Minimum interval between forced JWKS refreshes triggered by an unknown `kid`.
pub const DEFAULT_JWKS_MIN_REFRESH_INTERVAL: Duration = Duration::from_secs(30);

/// Decoded and verified claims from a Microsoft OIDC `id_token`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedIdTokenClaims {
    pub sub: Option<String>,
    pub iss: String,
    pub aud: String,
    pub exp: i64,
    pub iat: i64,
    pub nbf: Option<i64>,
    pub nonce: String,
}

#[derive(Debug, Deserialize)]
struct JwtHeader {
    alg: Option<String>,
    kid: Option<String>,
}

#[derive(Debug, Deserialize)]
struct JwtPayload {
    sub: Option<String>,
    iss: Option<String>,
    aud: Option<serde_json::Value>,
    exp: Option<i64>,
    iat: Option<i64>,
    nbf: Option<i64>,
    nonce: Option<String>,
}

/// Parses a JWT header and strictly enforces `alg == "RS256"` and non-empty `kid`.
pub fn parse_and_validate_jwt_header(
    id_token: &str,
) -> Result<(String, String, String, String), AuthError> {
    if id_token.len() > MAX_ID_TOKEN_BYTES {
        return Err(AuthError::InvalidResponse(
            "OIDC id_token exceeds maximum allowed size".into(),
        ));
    }
    let mut parts = id_token.split('.');
    let header_b64 = parts
        .next()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AuthError::InvalidResponse("malformed OIDC id_token header".into()))?;
    let payload_b64 = parts
        .next()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AuthError::InvalidResponse("malformed OIDC id_token payload".into()))?;
    let sig_b64 = parts
        .next()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AuthError::InvalidResponse("malformed OIDC id_token signature".into()))?;
    if parts.next().is_some() {
        return Err(AuthError::InvalidResponse(
            "OIDC id_token has unexpected extra segments".into(),
        ));
    }

    let header_bytes = base64url_decode(header_b64).map_err(|_| {
        AuthError::InvalidResponse("invalid base64url in OIDC id_token header".into())
    })?;
    let header: JwtHeader = serde_json::from_slice(&header_bytes)
        .map_err(|_| AuthError::InvalidResponse("invalid JSON in OIDC id_token header".into()))?;

    let alg = header
        .alg
        .as_deref()
        .ok_or_else(|| AuthError::InvalidResponse("OIDC id_token missing alg header".into()))?;
    if alg != "RS256" {
        return Err(AuthError::InvalidResponse(format!(
            "unsupported OIDC id_token algorithm: {alg}"
        )));
    }

    let kid = header
        .kid
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| AuthError::InvalidResponse("OIDC id_token missing kid header".into()))?;

    Ok((
        kid,
        header_b64.to_owned(),
        payload_b64.to_owned(),
        sig_b64.to_owned(),
    ))
}

/// Parses a Microsoft JWKS JSON document into a map of `kid -> RsaPublicKey`.
pub fn parse_jwks_rsa_keys(jwks_json: &str) -> Result<HashMap<String, RsaPublicKey>, AuthError> {
    #[derive(Deserialize)]
    struct RawJwks {
        keys: Vec<RawJwk>,
    }
    #[derive(Deserialize)]
    struct RawJwk {
        kty: Option<String>,
        #[serde(rename = "use")]
        key_use: Option<String>,
        kid: Option<String>,
        alg: Option<String>,
        n: Option<String>,
        e: Option<String>,
    }

    let raw: RawJwks = serde_json::from_str(jwks_json)
        .map_err(|_| AuthError::InvalidResponse("malformed JWKS JSON".into()))?;

    let mut map = HashMap::new();
    for jwk in raw.keys.into_iter().take(MAX_JWKS_KEYS) {
        if jwk.kty.as_deref() != Some("RSA") {
            continue;
        }
        if let Some(ref u) = jwk.key_use {
            if u != "sig" {
                continue;
            }
        }
        if let Some(ref alg) = jwk.alg {
            if alg != "RS256" {
                continue;
            }
        }
        let (Some(kid), Some(n_b64), Some(e_b64)) = (jwk.kid, jwk.n, jwk.e) else {
            continue;
        };
        if kid.trim().is_empty() {
            continue;
        }
        let Ok(n_bytes) = base64url_decode(&n_b64) else {
            continue;
        };
        let Ok(e_bytes) = base64url_decode(&e_b64) else {
            continue;
        };
        let n = BigUint::from_bytes_be(&n_bytes);
        let e = BigUint::from_bytes_be(&e_bytes);
        if let Ok(key) = RsaPublicKey::new(n, e) {
            if key.size() * 8 >= MIN_RSA_KEY_BITS {
                map.insert(kid, key);
            }
        }
    }

    if map.is_empty() {
        return Err(AuthError::InvalidResponse(
            "JWKS contained no usable RS256 public keys (>= 2048-bit)".into(),
        ));
    }
    Ok(map)
}

/// Cryptographically verifies an OIDC `id_token` (`RS256`) and validates all security claims.
pub fn verify_id_token(
    id_token: &str,
    rsa_key: &RsaPublicKey,
    expected_client_id: &str,
    expected_issuer: &str,
    expected_nonce: &str,
    now_unix: i64,
    clock_skew_secs: i64,
) -> Result<VerifiedIdTokenClaims, AuthError> {
    if expected_client_id.trim().is_empty() {
        return Err(AuthError::NotConfigured);
    }
    if expected_issuer.trim().is_empty() {
        return Err(AuthError::InvalidResponse(
            "expected OIDC issuer cannot be empty".into(),
        ));
    }
    if expected_nonce.is_empty() {
        return Err(AuthError::InvalidResponse(
            "expected OIDC nonce cannot be empty".into(),
        ));
    }
    if rsa_key.size() * 8 < MIN_RSA_KEY_BITS {
        return Err(AuthError::InvalidResponse(
            "RSA key size below minimum 2048 bits".into(),
        ));
    }

    let (_kid, header_b64, payload_b64, sig_b64) = parse_and_validate_jwt_header(id_token)?;

    // 1. Verify RSASSA-PKCS1-v1_5 + SHA-256 signature over "<header>.<payload>"
    let sig_bytes = base64url_decode(&sig_b64).map_err(|_| {
        AuthError::InvalidResponse("invalid base64url in OIDC id_token signature".into())
    })?;
    let signature = Signature::try_from(sig_bytes.as_slice())
        .map_err(|_| AuthError::InvalidResponse("malformed RS256 signature bytes".into()))?;
    let signing_input = format!("{header_b64}.{payload_b64}");
    let verifying_key = VerifyingKey::<Sha256>::new(rsa_key.clone());
    verifying_key
        .verify(signing_input.as_bytes(), &signature)
        .map_err(|_| {
            AuthError::InvalidResponse("OIDC id_token RS256 signature verification failed".into())
        })?;

    // 2. Decode payload claims
    let payload_bytes = base64url_decode(&payload_b64).map_err(|_| {
        AuthError::InvalidResponse("invalid base64url in OIDC id_token payload".into())
    })?;
    let payload: JwtPayload = serde_json::from_slice(&payload_bytes)
        .map_err(|_| AuthError::InvalidResponse("invalid JSON in OIDC id_token payload".into()))?;

    // 3. Validate issuer (exact match against trusted Microsoft endpoint)
    let iss = payload
        .iss
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AuthError::InvalidResponse("OIDC id_token missing iss claim".into()))?;
    if iss != expected_issuer {
        return Err(AuthError::InvalidResponse(
            "OIDC id_token issuer mismatch".into(),
        ));
    }

    // 4. Validate audience against OUTPOST Client ID
    let aud = match payload.aud {
        Some(serde_json::Value::String(s)) => s,
        Some(serde_json::Value::Array(arr)) if arr.len() == 1 => {
            arr[0].as_str().map(str::to_owned).ok_or_else(|| {
                AuthError::InvalidResponse("OIDC id_token aud entry is not a string".into())
            })?
        }
        _ => {
            return Err(AuthError::InvalidResponse(
                "OIDC id_token missing or unsupported aud claim".into(),
            ));
        }
    };
    if aud != expected_client_id.trim() {
        return Err(AuthError::InvalidResponse(
            "OIDC id_token audience mismatch".into(),
        ));
    }

    // 5. Validate temporal claims (exp, iat, optional nbf)
    let skew = clock_skew_secs.max(0);
    let exp = payload
        .exp
        .ok_or_else(|| AuthError::InvalidResponse("OIDC id_token missing exp claim".into()))?;
    if now_unix.saturating_sub(skew) >= exp {
        return Err(AuthError::InvalidResponse(
            "OIDC id_token has expired".into(),
        ));
    }

    let iat = payload
        .iat
        .ok_or_else(|| AuthError::InvalidResponse("OIDC id_token missing iat claim".into()))?;
    if iat > now_unix.saturating_add(skew) {
        return Err(AuthError::InvalidResponse(
            "OIDC id_token iat is in the future".into(),
        ));
    }

    if let Some(nbf) = payload.nbf {
        if now_unix.saturating_add(skew) < nbf {
            return Err(AuthError::InvalidResponse(
                "OIDC id_token is not yet valid (nbf)".into(),
            ));
        }
    }

    // 6. Validate nonce in constant time
    let nonce = payload
        .nonce
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AuthError::InvalidResponse("OIDC id_token missing nonce claim".into()))?;
    if !constant_time_eq(nonce.as_bytes(), expected_nonce.as_bytes()) {
        return Err(AuthError::InvalidResponse(
            "OIDC id_token nonce mismatch".into(),
        ));
    }

    Ok(VerifiedIdTokenClaims {
        sub: payload.sub,
        iss,
        aud,
        exp,
        iat,
        nbf: payload.nbf,
        nonce,
    })
}

/// Returns current UNIX timestamp in seconds.
pub fn current_unix_timestamp() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

struct CachedJwks {
    keys: HashMap<String, RsaPublicKey>,
    fetched_at: Instant,
}

/// In-memory JWKS cache supporting safe key rotation with rate-limited refresh on unknown `kid`.
pub struct JwksCache {
    inner: RwLock<Option<CachedJwks>>,
    ttl: Duration,
    min_refresh_interval: Duration,
}

impl Default for JwksCache {
    fn default() -> Self {
        Self::new(DEFAULT_JWKS_TTL, DEFAULT_JWKS_MIN_REFRESH_INTERVAL)
    }
}

impl JwksCache {
    pub fn new(ttl: Duration, min_refresh_interval: Duration) -> Self {
        Self {
            inner: RwLock::new(None),
            ttl,
            min_refresh_interval,
        }
    }

    /// Returns the RSA public key matching `kid`, fetching or refreshing JWKS if needed.
    /// An unknown `kid` triggers at most one refresh per `min_refresh_interval`.
    pub async fn get_key<H: AsyncHttpClient>(
        &self,
        kid: &str,
        http: &H,
        jwks_url: &str,
        timeout: Duration,
        cancel: &mut watch::Receiver<bool>,
    ) -> Result<RsaPublicKey, AuthError> {
        let now = Instant::now();
        let mut can_refresh = true;
        {
            let guard = self.inner.read().await;
            if let Some(ref cached) = *guard {
                let fresh = now.saturating_duration_since(cached.fetched_at) < self.ttl;
                if fresh {
                    if let Some(key) = cached.keys.get(kid) {
                        return Ok(key.clone());
                    }
                    can_refresh = now.saturating_duration_since(cached.fetched_at)
                        >= self.min_refresh_interval;
                }
            }
        }

        if !can_refresh {
            return Err(AuthError::InvalidResponse(
                "OIDC id_token signing key (kid) not found in cached JWKS".into(),
            ));
        }

        let resp = http
            .execute(
                HttpRequest {
                    method: "GET",
                    url: jwks_url.to_owned(),
                    content_type: "application/json",
                    bearer_token: None,
                    body: String::new(),
                },
                timeout,
                cancel,
            )
            .await?;
        if resp.status != 200 {
            return Err(AuthError::Network(format!(
                "JWKS fetch failed with HTTP {}",
                resp.status
            )));
        }

        let keys = parse_jwks_rsa_keys(&resp.body)?;
        let matched = keys.get(kid).cloned();
        {
            let mut guard = self.inner.write().await;
            *guard = Some(CachedJwks {
                keys,
                fetched_at: Instant::now(),
            });
        }

        matched.ok_or_else(|| {
            AuthError::InvalidResponse(
                "OIDC id_token signing key (kid) not found in refreshed JWKS".into(),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_client::HttpResponse;
    use crate::microsoft_oauth::base64url_encode;
    use rsa::pkcs1v15::SigningKey;
    use rsa::signature::{SignatureEncoding, Signer};
    use rsa::RsaPrivateKey;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    fn make_keypair() -> (RsaPrivateKey, RsaPublicKey) {
        let mut rng = rand::rngs::OsRng;
        let priv_key = RsaPrivateKey::new(&mut rng, 2048).unwrap();
        let pub_key = RsaPublicKey::from(&priv_key);
        (priv_key, pub_key)
    }

    fn sign_jwt(priv_key: &RsaPrivateKey, header_json: &str, payload_json: &str) -> String {
        let h = base64url_encode(header_json.as_bytes());
        let p = base64url_encode(payload_json.as_bytes());
        let signing_input = format!("{h}.{p}");
        let sk = SigningKey::<Sha256>::new(priv_key.clone());
        let sig = sk.sign(signing_input.as_bytes());
        format!("{signing_input}.{}", base64url_encode(&sig.to_bytes()))
    }

    #[test]
    fn verifies_valid_rs256_id_token_and_rejects_tampered_claims_or_algs() {
        let (priv_key, pub_key) = make_keypair();
        let (wrong_priv, _) = make_keypair();
        let now = 1_750_000_000i64;
        let cid = "12345678-1234-4234-8234-1234567890ab";
        let header = r#"{"alg":"RS256","kid":"k1","typ":"JWT"}"#;
        let good_payload = format!(
            r#"{{"sub":"user-1","iss":"{MICROSOFT_CONSUMERS_ISSUER}","aud":"{cid}","exp":{},"iat":{now},"nbf":{now},"nonce":"n-abc"}}"#,
            now + 600
        );

        let token = sign_jwt(&priv_key, header, &good_payload);
        let claims = verify_id_token(
            &token,
            &pub_key,
            cid,
            MICROSOFT_CONSUMERS_ISSUER,
            "n-abc",
            now,
            60,
        )
        .unwrap();
        assert_eq!(claims.aud, cid);
        assert_eq!(claims.iss, MICROSOFT_CONSUMERS_ISSUER);
        assert_eq!(claims.nonce, "n-abc");

        // Wrong signing key rejected
        let wrong_sig = sign_jwt(&wrong_priv, header, &good_payload);
        assert!(verify_id_token(
            &wrong_sig,
            &pub_key,
            cid,
            MICROSOFT_CONSUMERS_ISSUER,
            "n-abc",
            now,
            60
        )
        .is_err());

        // Unsupported algs rejected (none, HS256, RS384, ES256)
        for bad_alg in ["none", "HS256", "RS384", "ES256"] {
            let bad_hdr = format!(r#"{{"alg":"{bad_alg}","kid":"k1"}}"#);
            let bad_tok = sign_jwt(&priv_key, &bad_hdr, &good_payload);
            assert!(
                verify_id_token(
                    &bad_tok,
                    &pub_key,
                    cid,
                    MICROSOFT_CONSUMERS_ISSUER,
                    "n-abc",
                    now,
                    60,
                )
                .is_err(),
                "expected alg {bad_alg} to be rejected"
            );
        }

        // Missing or empty kid header rejected
        for bad_hdr in [
            r#"{"alg":"RS256","typ":"JWT"}"#,
            r#"{"alg":"RS256","kid":"","typ":"JWT"}"#,
            r#"{"alg":"RS256","kid":"   ","typ":"JWT"}"#,
        ] {
            let bad_tok = sign_jwt(&priv_key, bad_hdr, &good_payload);
            assert!(
                verify_id_token(
                    &bad_tok,
                    &pub_key,
                    cid,
                    MICROSOFT_CONSUMERS_ISSUER,
                    "n-abc",
                    now,
                    60,
                )
                .is_err(),
                "expected missing/empty kid header {bad_hdr} to be rejected"
            );
        }

        // Empty expected_nonce rejected
        assert!(verify_id_token(
            &token,
            &pub_key,
            cid,
            MICROSOFT_CONSUMERS_ISSUER,
            "",
            now,
            60
        )
        .is_err());

        // Missing nonce claim rejected
        let no_nonce_payload = format!(
            r#"{{"sub":"user-1","iss":"{MICROSOFT_CONSUMERS_ISSUER}","aud":"{cid}","exp":{},"iat":{now},"nbf":{now}}}"#,
            now + 600
        );
        let no_nonce_tok = sign_jwt(&priv_key, header, &no_nonce_payload);
        assert!(verify_id_token(
            &no_nonce_tok,
            &pub_key,
            cid,
            MICROSOFT_CONSUMERS_ISSUER,
            "n-abc",
            now,
            60
        )
        .is_err());

        // Wrong audience rejected
        assert!(verify_id_token(
            &token,
            &pub_key,
            "other-client-id",
            MICROSOFT_CONSUMERS_ISSUER,
            "n-abc",
            now,
            60
        )
        .is_err());

        // Wrong issuer rejected
        assert!(verify_id_token(
            &token,
            &pub_key,
            cid,
            "https://evil.example.com/v2.0",
            "n-abc",
            now,
            60
        )
        .is_err());

        // Wrong nonce rejected
        assert!(verify_id_token(
            &token,
            &pub_key,
            cid,
            MICROSOFT_CONSUMERS_ISSUER,
            "wrong-nonce",
            now,
            60
        )
        .is_err());

        // Expired token rejected
        assert!(verify_id_token(
            &token,
            &pub_key,
            cid,
            MICROSOFT_CONSUMERS_ISSUER,
            "n-abc",
            now + 700,
            60
        )
        .is_err());

        // Future nbf rejected
        let nbf_payload = format!(
            r#"{{"sub":"u","iss":"{MICROSOFT_CONSUMERS_ISSUER}","aud":"{cid}","exp":{},"iat":{now},"nbf":{},"nonce":"n-abc"}}"#,
            now + 600,
            now + 300
        );
        let nbf_tok = sign_jwt(&priv_key, header, &nbf_payload);
        assert!(verify_id_token(
            &nbf_tok,
            &pub_key,
            cid,
            MICROSOFT_CONSUMERS_ISSUER,
            "n-abc",
            now,
            60
        )
        .is_err());

        // Future iat rejected
        let iat_payload = format!(
            r#"{{"sub":"u","iss":"{MICROSOFT_CONSUMERS_ISSUER}","aud":"{cid}","exp":{},"iat":{},"nonce":"n-abc"}}"#,
            now + 600,
            now + 300
        );
        let iat_tok = sign_jwt(&priv_key, header, &iat_payload);
        assert!(verify_id_token(
            &iat_tok,
            &pub_key,
            cid,
            MICROSOFT_CONSUMERS_ISSUER,
            "n-abc",
            now,
            60
        )
        .is_err());
    }

    #[tokio::test]
    async fn jwks_cache_rotates_keys_and_rate_limits_unknown_kid() {
        struct MockJwksHttp {
            calls: Arc<AtomicUsize>,
            first: String,
            second: String,
        }
        impl AsyncHttpClient for MockJwksHttp {
            fn execute<'a>(
                &'a self,
                _req: HttpRequest,
                _timeout: Duration,
                _cancel: &'a mut watch::Receiver<bool>,
            ) -> crate::http_client::HttpFuture<'a> {
                Box::pin(async move {
                    let n = self.calls.fetch_add(1, Ordering::SeqCst);
                    let body = if n == 0 {
                        self.first.clone()
                    } else {
                        self.second.clone()
                    };
                    Ok(HttpResponse { status: 200, body })
                })
            }
        }

        let (_, k1) = make_keypair();
        let (_, k2) = make_keypair();
        let j1 = format!(
            r#"{{"keys":[{{"kty":"RSA","use":"sig","kid":"kid-1","alg":"RS256","n":"{}","e":"{}"}}]}}"#,
            base64url_encode(&k1.n().to_bytes_be()),
            base64url_encode(&k1.e().to_bytes_be())
        );
        let j2 = format!(
            r#"{{"keys":[{{"kty":"RSA","use":"sig","kid":"kid-2","alg":"RS256","n":"{}","e":"{}"}}]}}"#,
            base64url_encode(&k2.n().to_bytes_be()),
            base64url_encode(&k2.e().to_bytes_be())
        );

        let calls = Arc::new(AtomicUsize::new(0));
        let http = MockJwksHttp {
            calls: Arc::clone(&calls),
            first: j1,
            second: j2,
        };
        let cache = JwksCache::new(Duration::from_secs(60), Duration::ZERO);
        let (_tx, mut cancel) = watch::channel(false);

        assert!(cache
            .get_key(
                "kid-1",
                &http,
                "https://example.test/jwks",
                Duration::from_secs(2),
                &mut cancel
            )
            .await
            .is_ok());
        // Cached hit does not refetch
        assert!(cache
            .get_key(
                "kid-1",
                &http,
                "https://example.test/jwks",
                Duration::from_secs(2),
                &mut cancel
            )
            .await
            .is_ok());
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // Unknown kid triggers refresh and finds rotated key kid-2
        assert!(cache
            .get_key(
                "kid-2",
                &http,
                "https://example.test/jwks",
                Duration::from_secs(2),
                &mut cancel
            )
            .await
            .is_ok());
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        // Still-missing kid fails cleanly
        assert!(cache
            .get_key(
                "kid-missing",
                &http,
                "https://example.test/jwks",
                Duration::from_secs(2),
                &mut cancel
            )
            .await
            .is_err());
    }

    #[test]
    fn jwks_parser_rejects_weak_rsa_keys_and_non_rsa_entries() {
        let mut rng = rand::rngs::OsRng;
        let weak_priv = RsaPrivateKey::new(&mut rng, 1024).unwrap();
        let weak_pub = RsaPublicKey::from(&weak_priv);
        let weak_jwks = format!(
            r#"{{"keys":[{{"kty":"RSA","use":"sig","kid":"weak-1","alg":"RS256","n":"{}","e":"{}"}}]}}"#,
            base64url_encode(&weak_pub.n().to_bytes_be()),
            base64url_encode(&weak_pub.e().to_bytes_be())
        );
        assert!(parse_jwks_rsa_keys(&weak_jwks).is_err());

        let non_rsa = r#"{"keys":[{"kty":"EC","use":"sig","kid":"ec-1","alg":"ES256"}]}"#;
        assert!(parse_jwks_rsa_keys(non_rsa).is_err());
    }

    #[tokio::test]
    async fn jwks_cache_rate_limits_unknown_kid_and_handles_http_errors() {
        struct FailingJwksHttp {
            calls: Arc<AtomicUsize>,
        }
        impl AsyncHttpClient for FailingJwksHttp {
            fn execute<'a>(
                &'a self,
                _req: HttpRequest,
                _timeout: Duration,
                _cancel: &'a mut watch::Receiver<bool>,
            ) -> crate::http_client::HttpFuture<'a> {
                Box::pin(async move {
                    self.calls.fetch_add(1, Ordering::SeqCst);
                    Ok(HttpResponse {
                        status: 503,
                        body: "Service Unavailable".into(),
                    })
                })
            }
        }

        struct StaticJwksHttp {
            calls: Arc<AtomicUsize>,
            body: String,
        }
        impl AsyncHttpClient for StaticJwksHttp {
            fn execute<'a>(
                &'a self,
                _req: HttpRequest,
                _timeout: Duration,
                _cancel: &'a mut watch::Receiver<bool>,
            ) -> crate::http_client::HttpFuture<'a> {
                Box::pin(async move {
                    self.calls.fetch_add(1, Ordering::SeqCst);
                    Ok(HttpResponse {
                        status: 200,
                        body: self.body.clone(),
                    })
                })
            }
        }

        let (_tx, mut cancel) = watch::channel(false);

        // HTTP failure handled securely
        let fail_calls = Arc::new(AtomicUsize::new(0));
        let fail_http = FailingJwksHttp {
            calls: Arc::clone(&fail_calls),
        };
        let fail_cache = JwksCache::new(Duration::from_secs(60), Duration::from_secs(30));
        assert!(fail_cache
            .get_key(
                "kid-1",
                &fail_http,
                "https://example.test/jwks",
                Duration::from_secs(2),
                &mut cancel
            )
            .await
            .is_err());

        // Unknown kid within min_refresh_interval does NOT trigger a second network fetch
        let (_, k1) = make_keypair();
        let j1 = format!(
            r#"{{"keys":[{{"kty":"RSA","use":"sig","kid":"kid-1","alg":"RS256","n":"{}","e":"{}"}}]}}"#,
            base64url_encode(&k1.n().to_bytes_be()),
            base64url_encode(&k1.e().to_bytes_be())
        );
        let calls = Arc::new(AtomicUsize::new(0));
        let http = StaticJwksHttp {
            calls: Arc::clone(&calls),
            body: j1,
        };
        let cache = JwksCache::new(Duration::from_secs(60), Duration::from_secs(30));
        assert!(cache
            .get_key(
                "kid-1",
                &http,
                "https://example.test/jwks",
                Duration::from_secs(2),
                &mut cancel
            )
            .await
            .is_ok());
        assert!(cache
            .get_key(
                "kid-unknown",
                &http,
                "https://example.test/jwks",
                Duration::from_secs(2),
                &mut cancel
            )
            .await
            .is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
}
