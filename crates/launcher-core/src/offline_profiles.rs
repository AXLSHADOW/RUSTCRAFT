//! Local Offline Profiles for Minecraft: Java Edition offline-mode servers and single-player.
//!
//! Offline profiles are strictly separate from Microsoft accounts:
//! - They NEVER store access tokens, refresh tokens, Xbox tokens, or Minecraft Services tokens.
//! - They NEVER claim ownership or authenticated Microsoft status.
//! - They generate deterministic Minecraft-compatible UUIDv3 values using
//!   `MD5("OfflinePlayer:" + username)` (RFC 1321 + RFC 4122 v3/variant bits).

use std::path::Path;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

pub const OFFLINE_MULTIPLAYER_NOTICE: &str =
    "Offline profiles work only on Minecraft servers configured to allow offline-mode connections. They cannot join servers requiring authenticated Minecraft accounts.";

pub const DEV_OFFLINE_PROFILES_DISABLED_MSG: &str =
    "Username-only Offline Profiles are disabled in standard builds. Offline play in standard builds requires a previously authenticated Microsoft account with verified Minecraft: Java Edition ownership.";

/// Returns `true` only when compiled with the explicit `dev-offline-profiles` Cargo feature.
pub const fn dev_offline_profiles_enabled() -> bool {
    cfg!(feature = "dev-offline-profiles")
}

pub const MIN_OFFLINE_USERNAME_LEN: usize = 3;
pub const MAX_OFFLINE_USERNAME_LEN: usize = 16;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum OfflineProfileError {
    #[error("username must be between 3 and 16 characters")]
    InvalidLength,
    #[error("username may only contain letters (A-Z, a-z), numbers (0-9), and underscores (_)")]
    InvalidCharacters,
    #[error("an offline profile with username '{0}' already exists")]
    DuplicateUsername(String),
    #[error("offline profile not found: {0}")]
    NotFound(Uuid),
    #[error("failed to save offline profiles: {0}")]
    Io(String),
    #[error("{DEV_OFFLINE_PROFILES_DISABLED_MSG}")]
    DisabledInBuild,
}

/// Validates a Minecraft: Java Edition offline profile username:
/// 3–16 ASCII characters, letters (`A-Z`, `a-z`), digits (`0-9`), and underscore (`_`) only.
pub fn validate_minecraft_offline_username(username: &str) -> Result<String, OfflineProfileError> {
    let trimmed = username.trim();
    if trimmed.len() < MIN_OFFLINE_USERNAME_LEN || trimmed.len() > MAX_OFFLINE_USERNAME_LEN {
        return Err(OfflineProfileError::InvalidLength);
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(OfflineProfileError::InvalidCharacters);
    }
    Ok(trimmed.to_owned())
}

/// Computes the exact Minecraft: Java Edition offline UUID (RFC 4122 version 3 / MD5)
/// matching Java's `UUID.nameUUIDFromBytes(("OfflinePlayer:" + username).getBytes(UTF_8))`.
///
/// This is case-sensitive to match official Minecraft server offline-mode UUID derivation.
pub fn minecraft_offline_uuid(username: &str) -> Uuid {
    let input = format!("OfflinePlayer:{username}");
    let mut digest = md5_digest(input.as_bytes());
    // Set version to 3 (MD5 name-based UUID)
    digest[6] = (digest[6] & 0x0f) | 0x30;
    // Set variant to RFC 4122 (IETF 10xx)
    digest[8] = (digest[8] & 0x3f) | 0x80;
    Uuid::from_bytes(digest)
}

/// Non-authenticated local offline profile metadata stored in `offline_profiles.json`.
/// Deliberately contains NO OAuth, Xbox, or Minecraft Services token fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfflineProfile {
    pub id: Uuid,
    pub username: String,
    pub uuid: Uuid,
    pub created_at_unix: i64,
    pub last_used_unix: i64,
}

impl OfflineProfile {
    pub fn new(username: &str) -> Result<Self, OfflineProfileError> {
        let valid = validate_minecraft_offline_username(username)?;
        let now = current_unix_secs();
        Ok(Self {
            id: Uuid::new_v4(),
            uuid: minecraft_offline_uuid(&valid),
            username: valid,
            created_at_unix: now,
            last_used_unix: now,
        })
    }

    pub fn rename(&mut self, new_username: &str) -> Result<(), OfflineProfileError> {
        let valid = validate_minecraft_offline_username(new_username)?;
        self.uuid = minecraft_offline_uuid(&valid);
        self.username = valid;
        self.last_used_unix = current_unix_secs();
        Ok(())
    }
}

/// Persistent collection of locally managed offline profiles, stored separately from
/// Microsoft account metadata (`accounts.json`) and Windows Credential Manager.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfflineProfileRegistry {
    pub active_profile_id: Option<Uuid>,
    pub profiles: Vec<OfflineProfile>,
}

impl OfflineProfileRegistry {
    /// Loads `offline_profiles.json`, safely recovering to an empty registry if missing
    /// or corrupted, and validating/recomputing every loaded profile's username and UUID.
    ///
    /// When compiled without the `dev-offline-profiles` feature, always returns an empty
    /// registry so username-only profiles cannot be loaded into standard builds.
    pub fn load_or_default(path: &Path) -> (Self, Option<String>) {
        if !dev_offline_profiles_enabled() {
            return (Self::default(), None);
        }
        let Ok(raw) = std::fs::read_to_string(path) else {
            return (Self::default(), None);
        };
        let Ok(mut reg) = serde_json::from_str::<Self>(&raw) else {
            return (
                Self::default(),
                Some("Offline profiles file was unreadable; starting with empty list.".into()),
            );
        };
        reg.profiles.retain_mut(|p| {
            let Ok(valid_name) = validate_minecraft_offline_username(&p.username) else {
                return false;
            };
            p.username = valid_name;
            p.uuid = minecraft_offline_uuid(&p.username);
            if p.id.is_nil() {
                p.id = Uuid::new_v4();
            }
            true
        });
        if let Some(active) = reg.active_profile_id {
            if !reg.profiles.iter().any(|p| p.id == active) {
                reg.active_profile_id = reg.profiles.first().map(|p| p.id);
            }
        } else {
            reg.active_profile_id = reg.profiles.first().map(|p| p.id);
        }
        (reg, None)
    }

    /// Atomically saves the offline profile registry using a temp file and rename.
    pub fn save(&self, path: &Path) -> Result<(), OfflineProfileError> {
        if !dev_offline_profiles_enabled() {
            return Err(OfflineProfileError::DisabledInBuild);
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| OfflineProfileError::Io(e.to_string()))?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| OfflineProfileError::Io(e.to_string()))?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, json.as_bytes())
            .map_err(|e| OfflineProfileError::Io(e.to_string()))?;
        std::fs::rename(&tmp, path).map_err(|e| OfflineProfileError::Io(e.to_string()))?;
        Ok(())
    }

    pub fn create(&mut self, username: &str) -> Result<OfflineProfile, OfflineProfileError> {
        if !dev_offline_profiles_enabled() {
            return Err(OfflineProfileError::DisabledInBuild);
        }
        let valid = validate_minecraft_offline_username(username)?;
        if self
            .profiles
            .iter()
            .any(|p| p.username.eq_ignore_ascii_case(&valid))
        {
            return Err(OfflineProfileError::DuplicateUsername(valid));
        }
        let profile = OfflineProfile::new(&valid)?;
        self.active_profile_id = Some(profile.id);
        self.profiles.push(profile.clone());
        Ok(profile)
    }

    pub fn rename(
        &mut self,
        id: Uuid,
        new_username: &str,
    ) -> Result<OfflineProfile, OfflineProfileError> {
        if !dev_offline_profiles_enabled() {
            return Err(OfflineProfileError::DisabledInBuild);
        }
        let valid = validate_minecraft_offline_username(new_username)?;
        if self
            .profiles
            .iter()
            .any(|p| p.id != id && p.username.eq_ignore_ascii_case(&valid))
        {
            return Err(OfflineProfileError::DuplicateUsername(valid));
        }
        let Some(profile) = self.profiles.iter_mut().find(|p| p.id == id) else {
            return Err(OfflineProfileError::NotFound(id));
        };
        profile.rename(&valid)?;
        Ok(profile.clone())
    }

    pub fn delete(&mut self, id: Uuid) -> Result<(), OfflineProfileError> {
        if !dev_offline_profiles_enabled() {
            return Err(OfflineProfileError::DisabledInBuild);
        }
        let before = self.profiles.len();
        self.profiles.retain(|p| p.id != id);
        if self.profiles.len() == before {
            return Err(OfflineProfileError::NotFound(id));
        }
        if self.active_profile_id == Some(id) {
            self.active_profile_id = self.profiles.first().map(|p| p.id);
        }
        Ok(())
    }

    pub fn switch_active(&mut self, id: Uuid) -> Result<&OfflineProfile, OfflineProfileError> {
        if !dev_offline_profiles_enabled() {
            return Err(OfflineProfileError::DisabledInBuild);
        }
        let Some(profile) = self.profiles.iter_mut().find(|p| p.id == id) else {
            return Err(OfflineProfileError::NotFound(id));
        };
        profile.last_used_unix = current_unix_secs();
        self.active_profile_id = Some(id);
        Ok(profile)
    }

    pub fn active(&self) -> Option<&OfflineProfile> {
        if !dev_offline_profiles_enabled() {
            return None;
        }
        let id = self.active_profile_id?;
        self.profiles.iter().find(|p| p.id == id)
    }
}

fn current_unix_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

/// Minimal self-contained RFC 1321 MD5 implementation (zero external dependencies)
/// used strictly for Minecraft-compatible offline player UUIDv3 derivation.
fn md5_digest(input: &[u8]) -> [u8; 16] {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];

    let mut msg = input.to_vec();
    let bit_len = (input.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    let mut a0: u32 = 0x67452301;
    let mut b0: u32 = 0xefcdab89;
    let mut c0: u32 = 0x98badcfe;
    let mut d0: u32 = 0x10325476;

    for chunk in msg.chunks_exact(64) {
        let mut m = [0u32; 16];
        for (i, word) in m.iter_mut().enumerate() {
            *word = u32::from_le_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let temp = d;
            d = c;
            c = b;
            let sum = a.wrapping_add(f).wrapping_add(K[i]).wrapping_add(m[g]);
            b = b.wrapping_add(sum.rotate_left(S[i]));
            a = temp;
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }

    let mut out = [0u8; 16];
    out[0..4].copy_from_slice(&a0.to_le_bytes());
    out[4..8].copy_from_slice(&b0.to_le_bytes());
    out[8..12].copy_from_slice(&c0.to_le_bytes());
    out[12..16].copy_from_slice(&d0.to_le_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_minecraft_username_rules() {
        assert_eq!(
            validate_minecraft_offline_username("Steve").unwrap(),
            "Steve"
        );
        assert_eq!(validate_minecraft_offline_username("Ab_").unwrap(), "Ab_");
        assert_eq!(
            validate_minecraft_offline_username("Player_123456789").unwrap(),
            "Player_123456789"
        );
        assert_eq!(
            validate_minecraft_offline_username("ab"),
            Err(OfflineProfileError::InvalidLength)
        );
        assert_eq!(
            validate_minecraft_offline_username("Player_1234567890"),
            Err(OfflineProfileError::InvalidLength)
        );
        assert_eq!(
            validate_minecraft_offline_username("Bad-Name"),
            Err(OfflineProfileError::InvalidCharacters)
        );
        assert_eq!(
            validate_minecraft_offline_username("Bad Name"),
            Err(OfflineProfileError::InvalidCharacters)
        );
        assert_eq!(
            validate_minecraft_offline_username("../evil"),
            Err(OfflineProfileError::InvalidCharacters)
        );
    }

    #[test]
    fn minecraft_offline_uuid_matches_known_java_uuidv3_vectors() {
        // Known official Minecraft offline-mode UUIDv3 values:
        // UUID.nameUUIDFromBytes("OfflinePlayer:Notch".getBytes(UTF_8))
        assert_eq!(
            minecraft_offline_uuid("Notch").to_string(),
            "b50ad385-829d-3141-a216-7e7d7539ba7f"
        );
        // Case-sensitive (matches Minecraft server behavior)
        assert_ne!(
            minecraft_offline_uuid("Notch"),
            minecraft_offline_uuid("notch")
        );
        // Deterministic
        assert_eq!(
            minecraft_offline_uuid("Builder_01"),
            minecraft_offline_uuid("Builder_01")
        );
        // Must always be version 3
        assert_eq!(minecraft_offline_uuid("Steve").get_version_num(), 3);
    }

    #[test]
    #[cfg(feature = "dev-offline-profiles")]
    fn registry_crud_and_duplicate_rejection() {
        let mut reg = OfflineProfileRegistry::default();
        let p1 = reg.create("Explorer").unwrap();
        assert_eq!(reg.active().unwrap().id, p1.id);
        assert!(matches!(
            reg.create("explorer"),
            Err(OfflineProfileError::DuplicateUsername(_))
        ));

        let p2 = reg.create("Builder_2").unwrap();
        assert_eq!(reg.active().unwrap().id, p2.id);

        reg.switch_active(p1.id).unwrap();
        assert_eq!(reg.active().unwrap().username, "Explorer");

        let renamed = reg.rename(p1.id, "Explorer_Two").unwrap();
        assert_eq!(renamed.username, "Explorer_Two");
        assert_eq!(renamed.uuid, minecraft_offline_uuid("Explorer_Two"));

        reg.delete(p1.id).unwrap();
        assert_eq!(reg.active().unwrap().id, p2.id);
    }

    #[test]
    #[cfg(not(feature = "dev-offline-profiles"))]
    fn registry_blocks_operations_when_dev_feature_disabled() {
        assert!(!dev_offline_profiles_enabled());
        let mut reg = OfflineProfileRegistry::default();
        assert_eq!(
            reg.create("Explorer"),
            Err(OfflineProfileError::DisabledInBuild)
        );
        assert_eq!(
            reg.rename(Uuid::new_v4(), "Other"),
            Err(OfflineProfileError::DisabledInBuild)
        );
        assert_eq!(
            reg.delete(Uuid::new_v4()),
            Err(OfflineProfileError::DisabledInBuild)
        );
        assert_eq!(
            reg.switch_active(Uuid::new_v4()),
            Err(OfflineProfileError::DisabledInBuild)
        );
        assert!(reg.active().is_none());
        let path = std::env::temp_dir().join("outpost_disabled_offline_profiles_test.json");
        assert_eq!(reg.save(&path), Err(OfflineProfileError::DisabledInBuild));
    }
}
