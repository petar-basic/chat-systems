use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde::Serialize;
use shared_common::push_relay::{Platform, RelayPush, PUSH_PATH};
use uuid::Uuid;

use super::sender::PushPayload;

const PUBLIC_KEY_BYTES: usize = 65;
const RELAY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);
const AUTH_BYTES: usize = 16;

#[derive(Debug, Clone)]
pub struct RelayTarget {
    pub url: String,
    pub key: String,
}

impl RelayTarget {
    pub fn configured(&self) -> bool {
        !self.url.is_empty() && !self.key.is_empty()
    }

    pub async fn deliver(&self, http: &reqwest::Client, push: &RelayPush) -> Delivery {
        let response = http
            .post(format!("{}{}", self.url.trim_end_matches('/'), PUSH_PATH))
            .bearer_auth(&self.key)
            .timeout(RELAY_TIMEOUT)
            .json(push)
            .send()
            .await;
        match response {
            Err(e) => Delivery::Failed(format!("relay unreachable: {e}")),
            Ok(response) => match response.status().as_u16() {
                200 => Delivery::Sent,
                410 => Delivery::Gone,
                status => Delivery::Failed(format!("relay answered {status}")),
            },
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Delivery {
    Sent,
    Gone,
    Failed(String),
}

pub fn platform_of(device_platform: &str) -> Option<Platform> {
    match device_platform {
        "ios" => Some(Platform::Apns),
        "android" => Some(Platform::Fcm),
        _ => None,
    }
}

fn decoded(value: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(value.trim_end_matches('=')).ok()
}

pub fn usable_keys(p256dh: &str, auth: &str) -> bool {
    decoded(p256dh).is_some_and(|key| key.len() == PUBLIC_KEY_BYTES && key[0] == 4)
        && decoded(auth).is_some_and(|auth| auth.len() == AUTH_BYTES)
}

pub fn seal(p256dh: &str, auth: &str, plaintext: &[u8]) -> Result<String, String> {
    let public = decoded(p256dh).ok_or("the device key is not base64url")?;
    let auth = decoded(auth).ok_or("the device secret is not base64url")?;
    let sealed = ece::encrypt(&public, &auth, plaintext).map_err(|e| e.to_string())?;
    Ok(URL_SAFE_NO_PAD.encode(sealed))
}

#[derive(Debug, Serialize)]
pub struct PhonePush {
    pub title: String,
    pub body: String,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub badge: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub huddle: Option<PhoneRing>,
}

#[derive(Debug, Serialize)]
pub struct PhoneRing {
    pub huddle_id: Uuid,
    pub workspace_id: Uuid,
    pub from_user_id: Option<Uuid>,
}

impl PhonePush {
    pub fn message(payload: &PushPayload) -> Self {
        let path = match (
            &payload.workspace_id,
            &payload.channel_id,
            &payload.message_id,
        ) {
            (Some(ws), Some(channel), Some(message)) => {
                let thread = if payload.thread_parent_id.is_some() {
                    "?thread=1"
                } else {
                    ""
                };
                format!("/app/{ws}/{channel}/{message}{thread}")
            }
            (Some(ws), _, _) => format!("/app/{ws}"),
            _ => "/app".to_string(),
        };
        Self {
            title: payload.title.clone(),
            body: payload.body.clone(),
            path,
            badge: Some(payload.badge_count),
            group: payload
                .thread_parent_id
                .clone()
                .or_else(|| payload.channel_id.clone()),
            huddle: None,
        }
    }

    pub fn ring(
        caller: String,
        body: String,
        workspace_id: Uuid,
        huddle_id: Uuid,
        from_user_id: Option<Uuid>,
    ) -> Self {
        Self {
            title: caller,
            body,
            path: format!("/app/{workspace_id}"),
            badge: None,
            group: None,
            huddle: Some(PhoneRing {
                huddle_id,
                workspace_id,
                from_user_id,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload(thread: Option<&str>) -> PushPayload {
        PushPayload {
            title: "Ana in #general".into(),
            body: "deploy is red".into(),
            workspace_id: Some("w".into()),
            channel_id: Some("c".into()),
            message_id: Some("m".into()),
            thread_parent_id: thread.map(Into::into),
            badge_count: 3,
        }
    }

    #[test]
    fn a_message_opens_where_it_was_said() {
        assert_eq!(PhonePush::message(&payload(None)).path, "/app/w/c/m");
        let reply = PhonePush::message(&payload(Some("t")));
        assert_eq!(reply.path, "/app/w/c/m?thread=1");
        assert_eq!(reply.group.as_deref(), Some("t"));
        assert_eq!(reply.badge, Some(3));
    }

    #[test]
    fn only_the_phone_that_holds_the_key_can_read_a_push() {
        let (phone, auth) = ece::generate_keypair_and_auth_secret().unwrap();
        let components = phone.raw_components().unwrap();
        let p256dh = URL_SAFE_NO_PAD.encode(components.public_key());
        let auth_b64 = URL_SAFE_NO_PAD.encode(auth);
        assert!(usable_keys(&p256dh, &auth_b64));

        let sealed = seal(&p256dh, &auth_b64, b"{\"body\":\"deploy is red\"}").unwrap();
        let bytes = URL_SAFE_NO_PAD.decode(&sealed).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("deploy"));
        let opened = ece::decrypt(&components, &auth, &bytes).unwrap();
        assert_eq!(opened, b"{\"body\":\"deploy is red\"}");

        let (stranger, stranger_auth) = ece::generate_keypair_and_auth_secret().unwrap();
        assert!(ece::decrypt(&stranger.raw_components().unwrap(), &stranger_auth, &bytes).is_err());
    }

    #[test]
    fn a_device_key_must_be_a_p256_point_and_a_16_byte_secret() {
        let point = URL_SAFE_NO_PAD.encode([4u8; 65]);
        let secret = URL_SAFE_NO_PAD.encode([1u8; 16]);
        assert!(usable_keys(&point, &secret));
        assert!(!usable_keys(&URL_SAFE_NO_PAD.encode([4u8; 33]), &secret));
        assert!(!usable_keys(&point, &URL_SAFE_NO_PAD.encode([1u8; 8])));
        assert!(!usable_keys("not base64!", &secret));
    }
}
