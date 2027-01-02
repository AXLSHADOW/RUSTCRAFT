use std::fmt;
use std::time::{Duration, Instant};

use serde::Deserialize;
use uuid::Uuid;

use crate::microsoft_device::{
    AuthError, AuthTokens, DeviceCodePrompt, MinecraftProfile, SecretToken,
};

/// Documented Microsoft / Xbox Live / Minecraft Services HTTPS endpoints.
/// No client IDs, secrets, or account credentials are ever hardcoded.
pub const MICROSOFT_AUTHORIZE_ENDPOINT: &str =
    "https://login.microsoftonline.com/consumers/oauth2/v2.0/authorize";
pub const MICROSOFT_DEVICE_CODE_ENDPOINT: &str =
    "https://login.microsoftonline.com/consumers/oauth2/v2.0/devicecode";
pub const MICROSOFT_TOKEN_ENDPOINT: &str =
    "https://login.microsoftonline.com/consumers/oauth2/v2.0/token";
pub const XBOX_LIVE_AUTH_ENDPOINT: &str = "https://user.auth.xboxlive.com/user/authenticate";
pub const XSTS_AUTH_ENDPOINT: &str = "https://xsts.auth.xboxlive.com/xsts/authorize";
pub const MINECRAFT_LOGIN_ENDPOINT: &str =
    "https://api.minecraftservices.com/authentication/login_with_xbox";
pub const MINECRAFT_ENTITLEMENTS_ENDPOINT: &str =
    "https://api.minecraftservices.com/entitlements/mcstore";
pub const MINECRAFT_PROFILE_ENDPOINT: &str = "https://api.minecraftservices.com/minecraft/profile";
pub const MINECRAFT_SESSION_JOIN_ENDPOINT: &str =
    "https://sessionserver.mojang.com/session/minecraft/join";

/// Hard response-size cap protecting authentication parsers from oversized untrusted bodies.
pub const MAX_AUTH_RESPONSE_BYTES: usize = 128 * 1024;
/// Minimum/maximum Minecraft Java username bounds enforced on retrieved profiles.
pub const MIN_PROFILE_NAME_LEN: usize = 3;
pub const MAX_PROFILE_NAME_LEN: usize = 16;

/// Redacted Xbox Live / XSTS token pair. Never logs token content in `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct XboxToken {
    pub token: SecretToken,
    pub user_hash: String,
}

impl fmt::Debug for XboxToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("XboxToken")
            .field("token", &"[REDACTED]")
            .field("user_hash", &self.user_hash)
            .finish()
    }
}

fn check_response_size(body: &str) -> Result<(), AuthError> {
    if body.len() > MAX_AUTH_RESPONSE_BYTES {
        return Err(AuthError::InvalidResponse(format!(
            "authentication response exceeded max size of {MAX_AUTH_RESPONSE_BYTES} bytes"
        )));
    }
    Ok(())
}

/// Parses a Microsoft OAuth2 device-code initiation response.
pub fn parse_device_code_response(body: &str) -> Result<DeviceCodePrompt, AuthError> {
    check_response_size(body)?;
    #[derive(Deserialize)]
    struct Raw {
        device_code: String,
        user_code: String,
        verification_uri: String,
        expires_in: u64,
        #[serde(default = "default_interval")]
        interval: u64,
    }
    fn default_interval() -> u64 {
        5
    }
    let raw: Raw = serde_json::from_str(body)
        .map_err(|_| AuthError::InvalidResponse("malformed device code JSON".into()))?;
    if raw.device_code.is_empty() || raw.user_code.is_empty() || raw.verification_uri.is_empty() {
        return Err(AuthError::InvalidResponse(
            "device code response missing required fields".into(),
        ));
    }
    if !raw.verification_uri.starts_with("https://") {
        return Err(AuthError::InvalidResponse(
            "verification_uri must use HTTPS".into(),
        ));
    }
    Ok(DeviceCodePrompt {
        device_code: raw.device_code,
        user_code: raw.user_code,
        verification_uri: raw.verification_uri,
        expires_in_secs: raw.expires_in,
        interval_secs: raw.interval.max(1),
    })
}

/// Parses a Microsoft OAuth2 token / refresh response or standard OAuth2 polling error.
pub fn parse_oauth_token_response(body: &str, now: Instant) -> Result<AuthTokens, AuthError> {
    parse_oauth_token_response_with_nonce(body, now, None)
}

/// Parses a Microsoft OAuth2 token response and, when `expected_nonce` is `Some`,
/// requires and validates the OIDC `id_token` `nonce` claim.
pub fn parse_oauth_token_response_with_nonce(
    body: &str,
    now: Instant,
    expected_nonce: Option<&str>,
) -> Result<AuthTokens, AuthError> {
    check_response_size(body)?;
    #[derive(Deserialize)]
    struct Raw {
        access_token: Option<String>,
        refresh_token: Option<String>,
        expires_in: Option<u64>,
        id_token: Option<String>,
        error: Option<String>,
    }
    let raw: Raw = serde_json::from_str(body)
        .map_err(|_| AuthError::InvalidResponse("malformed OAuth token JSON".into()))?;
    if let Some(err_code) = raw.error.as_deref() {
        return match err_code {
            "authorization_pending" => Err(AuthError::AuthorizationPending),
            "slow_down" => Err(AuthError::SlowDown),
            "expired_token" => Err(AuthError::DeviceCodeExpired),
            "authorization_declined" | "access_denied" => Err(AuthError::Cancelled),
            "invalid_grant" => Err(AuthError::OAuthDenied("invalid_grant".into())),
            other => Err(AuthError::Network(format!("OAuth error: {other}"))),
        };
    }
    if let Some(nonce) = expected_nonce {
        let id_tok = raw
            .id_token
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                AuthError::InvalidResponse("missing OIDC id_token for nonce validation".into())
            })?;
        crate::microsoft_oauth::validate_id_token_nonce(id_tok, nonce)?;
    }
    let access = raw
        .access_token
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AuthError::InvalidResponse("missing access_token".into()))?;
    let ttl = raw
        .expires_in
        .ok_or_else(|| AuthError::InvalidResponse("missing expires_in".into()))?;
    Ok(AuthTokens {
        access_token: SecretToken::new(access),
        refresh_token: raw
            .refresh_token
            .filter(|s| !s.is_empty())
            .map(SecretToken::new),
        expires_at: now + Duration::from_secs(ttl),
    })
}

/// Parses an Xbox Live or XSTS JSON response, extracting the token and `uhs` user hash.
/// Maps documented Xbox `XErr` codes without exposing any sensitive token values.
pub fn parse_xbox_token_response(body: &str) -> Result<XboxToken, AuthError> {
    check_response_size(body)?;
    #[derive(Deserialize)]
    struct XuiEntry {
        uhs: String,
    }
    #[derive(Deserialize)]
    struct DisplayClaims {
        xui: Vec<XuiEntry>,
    }
    #[derive(Deserialize)]
    struct Raw {
        #[serde(rename = "Token")]
        token: Option<String>,
        #[serde(rename = "DisplayClaims")]
        display_claims: Option<DisplayClaims>,
        #[serde(rename = "XErr")]
        xerr: Option<u64>,
    }
    let raw: Raw = serde_json::from_str(body)
        .map_err(|_| AuthError::InvalidResponse("malformed Xbox/XSTS JSON".into()))?;
    if let Some(xerr) = raw.xerr {
        let msg = match xerr {
            2148916233 => "Microsoft account does not have an Xbox profile",
            2148916235 => "Xbox Live is unavailable in this country/region",
            2148916236 | 2148916237 => "Account requires adult verification on Xbox.com",
            2148916238 => "Child account must be added to a family before signing in",
            _ => "Xbox/XSTS authorization rejected",
        };
        return Err(AuthError::Network(format!("{msg} (XErr {xerr})")));
    }
    let token = raw
        .token
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AuthError::InvalidResponse("missing Xbox Token field".into()))?;
    let user_hash = raw
        .display_claims
        .and_then(|c| c.xui.into_iter().next())
        .map(|x| x.uhs)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AuthError::InvalidResponse("missing DisplayClaims.xui[0].uhs".into()))?;
    Ok(XboxToken {
        token: SecretToken::new(token),
        user_hash,
    })
}

/// Parses the Minecraft Services `login_with_xbox` response into an [`AuthTokens`] value.
pub fn parse_mc_login_response(body: &str, now: Instant) -> Result<AuthTokens, AuthError> {
    check_response_size(body)?;
    #[derive(Deserialize)]
    struct Raw {
        access_token: Option<String>,
        expires_in: Option<u64>,
    }
    let raw: Raw = serde_json::from_str(body)
        .map_err(|_| AuthError::InvalidResponse("malformed Minecraft login JSON".into()))?;
    let access = raw
        .access_token
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AuthError::InvalidResponse("missing Minecraft access_token".into()))?;
    let ttl = raw
        .expires_in
        .ok_or_else(|| AuthError::InvalidResponse("missing Minecraft expires_in".into()))?;
    Ok(AuthTokens {
        access_token: SecretToken::new(access),
        refresh_token: None,
        expires_at: now + Duration::from_secs(ttl),
    })
}

/// Verifies Minecraft Java Edition ownership from `entitlements/mcstore`.
/// Never assumes Xbox Live login implies game ownership.
pub fn parse_mc_entitlements_response(body: &str) -> Result<bool, AuthError> {
    check_response_size(body)?;
    #[derive(Deserialize)]
    struct Item {
        name: String,
    }
    #[derive(Deserialize)]
    struct Raw {
        items: Vec<Item>,
    }
    let raw: Raw = serde_json::from_str(body)
        .map_err(|_| AuthError::InvalidResponse("malformed entitlements JSON".into()))?;
    Ok(raw
        .items
        .iter()
        .any(|i| i.name == "product_minecraft" || i.name == "game_minecraft"))
}

/// Parses the Minecraft Java profile from `minecraft/profile` and validates UUID/username.
pub fn parse_mc_profile_response(body: &str) -> Result<Option<MinecraftProfile>, AuthError> {
    check_response_size(body)?;
    #[derive(Deserialize)]
    struct Raw {
        id: Option<String>,
        name: Option<String>,
        error: Option<String>,
    }
    let raw: Raw = serde_json::from_str(body)
        .map_err(|_| AuthError::InvalidResponse("malformed Minecraft profile JSON".into()))?;
    if raw.error.as_deref() == Some("NOT_FOUND") {
        return Ok(None);
    }
    let id_str = raw
        .id
        .ok_or_else(|| AuthError::InvalidResponse("missing profile id".into()))?;
    let id = Uuid::parse_str(&id_str)
        .map_err(|_| AuthError::InvalidResponse("invalid profile UUID".into()))?;
    let name = raw
        .name
        .ok_or_else(|| AuthError::InvalidResponse("missing profile name".into()))?;
    if !(MIN_PROFILE_NAME_LEN..=MAX_PROFILE_NAME_LEN).contains(&name.len())
        || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(AuthError::InvalidResponse(
            "invalid Minecraft profile username".into(),
        ));
    }
    Ok(Some(MinecraftProfile { id, name }))
}

/// Injectable HTTP exchange trait covering the Xbox Live → XSTS → Minecraft Services chain.
/// Production HTTPS wiring can implement this trait without touching protocol or parser code.
pub trait XboxChainTransport: Send + Sync {
    fn authenticate_xbox_live(&self, ms_access_token: &SecretToken)
        -> Result<XboxToken, AuthError>;
    fn authorize_xsts(&self, xbl_token: &XboxToken) -> Result<XboxToken, AuthError>;
    fn login_minecraft_services(&self, xsts_token: &XboxToken) -> Result<AuthTokens, AuthError>;
}

/// Exchanges a verified Microsoft OAuth access token for a Minecraft Services access token.
pub fn exchange_ms_token_for_minecraft<T: XboxChainTransport>(
    transport: &T,
    ms_access_token: &SecretToken,
) -> Result<AuthTokens, AuthError> {
    let xbl = transport.authenticate_xbox_live(ms_access_token)?;
    let xsts = transport.authorize_xsts(&xbl)?;
    if xbl.user_hash != xsts.user_hash {
        return Err(AuthError::InvalidResponse(
            "XSTS user hash mismatch against Xbox Live token".into(),
        ));
    }
    transport.login_minecraft_services(&xsts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_device_code_and_oauth_responses_and_errors() {
        let dc = parse_device_code_response(
            r#"{"device_code":"d","user_code":"ABCD-EFGH","verification_uri":"https://microsoft.com/devicelogin","expires_in":900,"interval":5}"#,
        )
        .unwrap();
        assert_eq!(dc.user_code, "ABCD-EFGH");
        assert!(parse_device_code_response(
            r#"{"device_code":"d","user_code":"u","verification_uri":"http://insecure.example","expires_in":900}"#,
        )
        .is_err());

        let now = Instant::now();
        let tok = parse_oauth_token_response(
            r#"{"access_token":"secret-ms-token","refresh_token":"secret-refresh","expires_in":3600}"#,
            now,
        )
        .unwrap();
        assert!(!format!("{tok:?}").contains("secret-ms-token"));
        assert!(!format!("{tok:?}").contains("secret-refresh"));
        assert!(!tok.is_expired(now));
        assert!(tok.is_expired(now + Duration::from_secs(3601)));

        assert_eq!(
            parse_oauth_token_response(r#"{"error":"authorization_pending"}"#, now).unwrap_err(),
            AuthError::AuthorizationPending
        );
        assert_eq!(
            parse_oauth_token_response(r#"{"error":"slow_down"}"#, now).unwrap_err(),
            AuthError::SlowDown
        );
        assert_eq!(
            parse_oauth_token_response(r#"{"error":"expired_token"}"#, now).unwrap_err(),
            AuthError::DeviceCodeExpired
        );
        assert_eq!(
            parse_oauth_token_response(r#"{"error":"authorization_declined"}"#, now).unwrap_err(),
            AuthError::Cancelled
        );
    }

    #[test]
    fn parses_xbl_xsts_entitlements_and_profile_safely() {
        let xbl = parse_xbox_token_response(
            r#"{"Token":"super-secret-xbl","DisplayClaims":{"xui":[{"uhs":"123456"}]}}"#,
        )
        .unwrap();
        assert!(!format!("{xbl:?}").contains("super-secret-xbl"));
        assert_eq!(xbl.user_hash, "123456");

        let xerr = parse_xbox_token_response(r#"{"XErr":2148916233}"#).unwrap_err();
        assert!(xerr.to_string().contains("2148916233"));

        let now = Instant::now();
        let mc = parse_mc_login_response(
            r#"{"access_token":"secret-mc-jwt","expires_in":86400}"#,
            now,
        )
        .unwrap();
        assert!(!format!("{mc:?}").contains("secret-mc-jwt"));

        assert!(
            parse_mc_entitlements_response(r#"{"items":[{"name":"product_minecraft"}]}"#).unwrap()
        );
        assert!(
            !parse_mc_entitlements_response(r#"{"items":[{"name":"unrelated_game"}]}"#).unwrap()
        );

        let prof = parse_mc_profile_response(
            r#"{"id":"11112222333344445555666677778888","name":"OutpostPlayer"}"#,
        )
        .unwrap()
        .unwrap();
        assert_eq!(prof.name, "OutpostPlayer");
        assert!(parse_mc_profile_response(r#"{"error":"NOT_FOUND"}"#)
            .unwrap()
            .is_none());
        assert!(parse_mc_profile_response(r#"{"id":"not-a-uuid","name":"Bad"}"#).is_err());

        // Oversized response rejected
        let huge = "a".repeat(MAX_AUTH_RESPONSE_BYTES + 1);
        assert!(parse_mc_profile_response(&huge).is_err());
    }

    #[test]
    fn exchange_chain_rejects_mismatched_user_hash() {
        struct BadUhsTransport;
        impl XboxChainTransport for BadUhsTransport {
            fn authenticate_xbox_live(&self, _: &SecretToken) -> Result<XboxToken, AuthError> {
                Ok(XboxToken {
                    token: SecretToken::new("xbl"),
                    user_hash: "aaa".into(),
                })
            }
            fn authorize_xsts(&self, _: &XboxToken) -> Result<XboxToken, AuthError> {
                Ok(XboxToken {
                    token: SecretToken::new("xsts"),
                    user_hash: "bbb".into(),
                })
            }
            fn login_minecraft_services(&self, _: &XboxToken) -> Result<AuthTokens, AuthError> {
                unreachable!("must reject mismatched user hash before MC login")
            }
        }
        assert!(
            exchange_ms_token_for_minecraft(&BadUhsTransport, &SecretToken::new("ms-token"),)
                .is_err()
        );
    }
}
