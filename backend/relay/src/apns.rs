use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use jsonwebtoken::{Algorithm, EncodingKey, Header};
use serde::Deserialize;
use serde_json::json;
use shared_common::push_relay::{PushKind, RelayPush};

use crate::config::ApnsConfig;
use crate::Outcome;

const TOKEN_LIFETIME: Duration = Duration::from_secs(50 * 60);
const FALLBACK_TITLE: &str = "Chat Systems";
const FALLBACK_BODY: &str = "New message";

pub struct Apns {
    endpoint: String,
    key_id: String,
    team_id: String,
    topic: String,
    key: EncodingKey,
    http: reqwest::Client,
    token: Mutex<Option<(String, Instant)>>,
}

#[derive(Deserialize)]
struct Refusal {
    reason: Option<String>,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

impl Apns {
    pub fn new(config: &ApnsConfig) -> anyhow::Result<Self> {
        Ok(Self {
            endpoint: config.endpoint.trim_end_matches('/').to_string(),
            key_id: config.key_id.clone(),
            team_id: config.team_id.clone(),
            topic: config.topic.clone(),
            key: EncodingKey::from_ec_pem(&config.key_pem)?,
            http: reqwest::Client::builder()
                .http2_prior_knowledge()
                .timeout(Duration::from_secs(10))
                .build()?,
            token: Mutex::new(None),
        })
    }

    fn bearer(&self) -> Result<String, String> {
        let mut cached = self.token.lock().map_err(|_| "token lock poisoned")?;
        if let Some((token, made)) = cached.as_ref() {
            if made.elapsed() < TOKEN_LIFETIME {
                return Ok(token.clone());
            }
        }
        let mut header = Header::new(Algorithm::ES256);
        header.kid = Some(self.key_id.clone());
        let claims = json!({ "iss": self.team_id, "iat": now_secs() });
        let token = jsonwebtoken::encode(&header, &claims, &self.key)
            .map_err(|e| format!("signing the provider token: {e}"))?;
        *cached = Some((token.clone(), Instant::now()));
        Ok(token)
    }

    fn forget_bearer(&self) {
        if let Ok(mut cached) = self.token.lock() {
            *cached = None;
        }
    }

    pub async fn send(&self, push: &RelayPush) -> Outcome {
        let bearer = match self.bearer() {
            Ok(bearer) => bearer,
            Err(e) => return Outcome::Failed(e),
        };
        let (push_type, topic, body) = match push.kind {
            PushKind::Message => (
                "alert",
                self.topic.clone(),
                json!({
                    "aps": {
                        "alert": { "title": FALLBACK_TITLE, "body": FALLBACK_BODY },
                        "mutable-content": 1,
                        "sound": "default",
                    },
                    "k": push.key_id,
                    "e": push.payload,
                }),
            ),
            PushKind::Ring => (
                "voip",
                format!("{}.voip", self.topic),
                json!({ "k": push.key_id, "e": push.payload }),
            ),
        };
        let expires = now_secs() + push.kind.ttl_secs();
        let request = self
            .http
            .post(format!("{}/3/device/{}", self.endpoint, push.token))
            .bearer_auth(bearer)
            .header("apns-topic", topic)
            .header("apns-push-type", push_type)
            .header("apns-priority", "10")
            .header("apns-expiration", expires.to_string())
            .json(&body);
        let response = match crate::send_once_more(request).await {
            Ok(response) => response,
            Err(e) => return Outcome::Failed(crate::unreachable("apns", e)),
        };
        let status = response.status().as_u16();
        if status == 200 {
            return Outcome::Sent;
        }
        let reason = response
            .json::<Refusal>()
            .await
            .ok()
            .and_then(|r| r.reason)
            .unwrap_or_default();
        match (status, reason.as_str()) {
            (410, _) | (400, "BadDeviceToken" | "DeviceTokenNotForTopic") => Outcome::Gone,
            (403, "ExpiredProviderToken" | "InvalidProviderToken") => {
                self.forget_bearer();
                Outcome::Failed(format!("apns {status} {reason}"))
            }
            _ => Outcome::Failed(format!("apns {status} {reason}")),
        }
    }
}
