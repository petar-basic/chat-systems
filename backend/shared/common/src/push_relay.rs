use serde::{Deserialize, Serialize};

pub const PUSH_PATH: &str = "/v1/push";

pub const MAX_PAYLOAD_CHARS: usize = 3000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Apns,
    Fcm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PushKind {
    Message,
    Ring,
}

impl PushKind {
    pub fn ttl_secs(self) -> u64 {
        match self {
            PushKind::Message => 900,
            PushKind::Ring => 60,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayPush {
    pub platform: Platform,
    pub token: String,
    pub kind: PushKind,
    pub key_id: String,
    pub payload: String,
}

pub fn is_opaque(value: &str, most: usize) -> bool {
    !value.is_empty()
        && value.len() <= most
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':'))
}

impl RelayPush {
    pub fn is_well_formed(&self) -> bool {
        is_opaque(&self.token, 4096)
            && is_opaque(&self.key_id, 64)
            && is_opaque(&self.payload, MAX_PAYLOAD_CHARS)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RelayStatus {
    Sent,
    Gone,
    Failed,
    Unauthorized,
    Limited,
    Unavailable,
    Invalid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayAnswer {
    pub status: RelayStatus,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push(token: &str, payload: &str) -> RelayPush {
        RelayPush {
            platform: Platform::Fcm,
            token: token.into(),
            kind: PushKind::Message,
            key_id: "k1".into(),
            payload: payload.into(),
        }
    }

    #[test]
    fn a_token_cannot_carry_a_path_or_a_query() {
        assert!(push("dGVzdA:APA91b-x_y", "abc").is_well_formed());
        assert!(!push("../../3/device/other", "abc").is_well_formed());
        assert!(!push("token?x=1", "abc").is_well_formed());
        assert!(!push("", "abc").is_well_formed());
    }

    #[test]
    fn a_payload_is_base64url_and_small() {
        assert!(!push("t", "not base64!").is_well_formed());
        assert!(!push("t", &"a".repeat(MAX_PAYLOAD_CHARS + 1)).is_well_formed());
        assert!(push("t", &"a".repeat(MAX_PAYLOAD_CHARS)).is_well_formed());
    }
}
