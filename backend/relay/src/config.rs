use anyhow::{bail, Context};
use serde::Deserialize;

const DEFAULT_APNS: &str = "https://api.push.apple.com";
const DEFAULT_FCM: &str = "https://fcm.googleapis.com";
const LEAST_SECRET_BYTES: usize = 32;

#[derive(Clone)]
pub struct Config {
    pub port: u16,
    pub secret: Vec<u8>,
    pub revoked: Vec<String>,
    pub per_minute: u64,
    pub apns: Option<ApnsConfig>,
    pub fcm: Option<FcmConfig>,
}

#[derive(Clone)]
pub struct ApnsConfig {
    pub endpoint: String,
    pub key_pem: Vec<u8>,
    pub key_id: String,
    pub team_id: String,
    pub topic: String,
}

#[derive(Clone)]
pub struct FcmConfig {
    pub endpoint: String,
    pub account: ServiceAccount,
}

#[derive(Clone, Deserialize)]
pub struct ServiceAccount {
    pub project_id: String,
    pub client_email: String,
    pub private_key: String,
    pub token_uri: String,
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

impl Config {
    pub fn from_env() -> anyhow::Result<Self> {
        let secret = env("RELAY_SECRET").context("RELAY_SECRET is required")?;
        if secret.len() < LEAST_SECRET_BYTES {
            bail!("RELAY_SECRET needs at least {LEAST_SECRET_BYTES} characters");
        }
        Ok(Self {
            port: env("PORT")
                .map(|v| v.parse())
                .transpose()
                .context("PORT is not a port")?
                .unwrap_or(3100),
            secret: secret.into_bytes(),
            revoked: env("RELAY_REVOKED_SERVERS")
                .map(|v| v.split(',').map(|s| s.trim().to_string()).collect())
                .unwrap_or_default(),
            per_minute: env("RELAY_PUSHES_PER_MINUTE")
                .map(|v| v.parse())
                .transpose()
                .context("RELAY_PUSHES_PER_MINUTE is not a number")?
                .unwrap_or(600),
            apns: Self::apns()?,
            fcm: Self::fcm()?,
        })
    }

    fn apns() -> anyhow::Result<Option<ApnsConfig>> {
        let Some(path) = env("APNS_KEY_FILE") else {
            return Ok(None);
        };
        Ok(Some(ApnsConfig {
            endpoint: env("APNS_ENDPOINT").unwrap_or_else(|| DEFAULT_APNS.into()),
            key_pem: std::fs::read(&path).with_context(|| format!("reading {path}"))?,
            key_id: env("APNS_KEY_ID").context("APNS_KEY_ID is required with APNS_KEY_FILE")?,
            team_id: env("APNS_TEAM_ID").context("APNS_TEAM_ID is required with APNS_KEY_FILE")?,
            topic: env("APNS_TOPIC").unwrap_or_else(|| "com.chatsystems.mobile".into()),
        }))
    }

    fn fcm() -> anyhow::Result<Option<FcmConfig>> {
        let Some(path) = env("FCM_SERVICE_ACCOUNT_FILE") else {
            return Ok(None);
        };
        let raw = std::fs::read(&path).with_context(|| format!("reading {path}"))?;
        let account: ServiceAccount = serde_json::from_slice(&raw)
            .context("FCM_SERVICE_ACCOUNT_FILE is not a service account")?;
        Ok(Some(FcmConfig {
            endpoint: env("FCM_ENDPOINT").unwrap_or_else(|| DEFAULT_FCM.into()),
            account,
        }))
    }
}
