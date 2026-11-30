use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use jsonwebtoken::{Algorithm, EncodingKey, Header};
use serde::Deserialize;
use serde_json::json;
use shared_common::push_relay::{PushKind, RelayPush};
use tokio::sync::Mutex;

use crate::config::{FcmConfig, ServiceAccount};
use crate::Outcome;

const SCOPE: &str = "https://www.googleapis.com/auth/firebase.messaging";
const GRANT: &str = "urn:ietf:params:oauth:grant-type:jwt-bearer";
const EARLY: Duration = Duration::from_secs(300);

pub struct Fcm {
    endpoint: String,
    account: ServiceAccount,
    key: EncodingKey,
    http: reqwest::Client,
    token: Mutex<Option<(String, Instant)>>,
}

#[derive(Deserialize)]
struct Granted {
    access_token: String,
    expires_in: u64,
}

#[derive(Deserialize)]
struct Refusal {
    error: Option<RefusalError>,
}

#[derive(Deserialize)]
struct RefusalError {
    status: Option<String>,
    message: Option<String>,
    #[serde(default)]
    details: Vec<RefusalDetail>,
}

#[derive(Deserialize)]
struct RefusalDetail {
    #[serde(rename = "fieldViolations", default)]
    field_violations: Vec<FieldViolation>,
}

#[derive(Deserialize)]
struct FieldViolation {
    field: String,
}

impl RefusalError {
    fn about_target(&self) -> bool {
        self.details
            .iter()
            .flat_map(|d| &d.field_violations)
            .any(|v| v.field == "message.fid" || v.field == "message.token")
            || self
                .message
                .as_deref()
                .is_some_and(|m| m.contains("registration token"))
    }
}

impl Fcm {
    pub fn new(config: &FcmConfig) -> anyhow::Result<Self> {
        Ok(Self {
            endpoint: config.endpoint.trim_end_matches('/').to_string(),
            key: EncodingKey::from_rsa_pem(config.account.private_key.as_bytes())?,
            account: config.account.clone(),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                .build()?,
            token: Mutex::new(None),
        })
    }

    async fn bearer(&self) -> Result<String, String> {
        let mut cached = self.token.lock().await;
        if let Some((token, until)) = cached.as_ref() {
            if Instant::now() < *until {
                return Ok(token.clone());
            }
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or_default();
        let claims = json!({
            "iss": self.account.client_email,
            "scope": SCOPE,
            "aud": self.account.token_uri,
            "iat": now,
            "exp": now + 3600,
        });
        let assertion = jsonwebtoken::encode(&Header::new(Algorithm::RS256), &claims, &self.key)
            .map_err(|e| format!("signing the token request: {e}"))?;
        let granted: Granted = self
            .http
            .post(&self.account.token_uri)
            .form(&[("grant_type", GRANT), ("assertion", assertion.as_str())])
            .send()
            .await
            .map_err(|e| format!("google token endpoint unreachable: {e}"))?
            .error_for_status()
            .map_err(|e| format!("google refused the token request: {e}"))?
            .json()
            .await
            .map_err(|e| format!("google token answer unreadable: {e}"))?;
        let lifetime = Duration::from_secs(granted.expires_in).saturating_sub(EARLY);
        *cached = Some((granted.access_token.clone(), Instant::now() + lifetime));
        Ok(granted.access_token)
    }

    async fn forget_bearer(&self) {
        *self.token.lock().await = None;
    }

    pub async fn send(&self, push: &RelayPush) -> Outcome {
        let bearer = match self.bearer().await {
            Ok(bearer) => bearer,
            Err(e) => return Outcome::Failed(e),
        };
        let kind = match push.kind {
            PushKind::Message => "message",
            PushKind::Ring => "ring",
        };
        let body = json!({
            "message": {
                "fid": push.token,
                "data": { "t": kind, "k": push.key_id, "e": push.payload },
                "android": {
                    "priority": "HIGH",
                    "ttl": format!("{}s", push.kind.ttl_secs()),
                },
            }
        });
        let request = self
            .http
            .post(format!(
                "{}/v1/projects/{}/messages:send",
                self.endpoint, self.account.project_id
            ))
            .bearer_auth(bearer)
            .json(&body);
        let response = match crate::send_once_more(request).await {
            Ok(response) => response,
            Err(e) => return Outcome::Failed(crate::unreachable("fcm", e)),
        };
        let status = response.status().as_u16();
        if status == 200 {
            return Outcome::Sent;
        }
        let error = response.json::<Refusal>().await.ok().and_then(|r| r.error);
        let named = error
            .as_ref()
            .and_then(|e| e.status.clone())
            .unwrap_or_default();
        let about_target = error.as_ref().is_some_and(RefusalError::about_target);
        match status {
            404 => Outcome::Gone,
            400 if about_target => Outcome::Gone,
            401 => {
                self.forget_bearer().await;
                Outcome::Failed(format!("fcm {status} {named}"))
            }
            _ => Outcome::Failed(format!("fcm {status} {named}")),
        }
    }
}
