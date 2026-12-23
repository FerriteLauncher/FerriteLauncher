use crate::auth::{Session, UserType};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum OfflineError {
    #[error("player name must be 3 to 16 characters of A-Z, a-z, 0-9 or _ (got {0:?})")]
    InvalidName(String),
}

/// UUID the game uses for an offline player:
/// a name-based (version 3, MD5) UUID of `OfflinePlayer:<name>`,
/// matching Java's `UUID.nameUUIDFromBytes`. Returned without dashes.
pub fn offline_uuid(name: &str) -> String {
    let mut bytes = md5::compute(format!("OfflinePlayer:{name}")).0;
    bytes[6] = (bytes[6] & 0x0f) | 0x30;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Session for offline play. The access token is a placeholder; online
/// servers and Realms will reject it.
pub fn offline(name: &str) -> Result<Session, OfflineError> {
    let valid = (3..=16).contains(&name.len())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !valid {
        return Err(OfflineError::InvalidName(name.to_owned()));
    }
    Ok(Session {
        name: name.to_owned(),
        uuid: offline_uuid(name),
        access_token: "0".to_owned(),
        user_type: UserType::Legacy,
        xuid: None,
        expires_at: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_java_name_uuid() {
        // Java: UUID.nameUUIDFromBytes("OfflinePlayer:Notch".getBytes(UTF_8))
        assert_eq!(offline_uuid("Notch"), "b50ad385829d3141a2167e7d7539ba7f");
    }

    #[test]
    fn validates_names() {
        assert!(offline("Steve").is_ok());
        assert!(offline("ab").is_err());
        assert!(offline("has space").is_err());
        assert!(offline("seventeen_chars__").is_err());
    }
}
