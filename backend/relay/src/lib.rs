pub mod apns;
pub mod config;
pub mod fcm;
pub mod keys;
pub mod limit;

#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{DefaultBodyLimit, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use shared_common::push_relay::{
    Platform, PushKind, RelayAnswer, RelayPush, RelayStatus, PUSH_PATH,
};

use crate::apns::Apns;
use crate::config::Config;
use crate::fcm::Fcm;
use crate::keys::Keys;
use crate::limit::Limiter;

const BODY_LIMIT: usize = 16 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Sent,
    Gone,
    Failed(String),
}

pub struct Relay {
    pub keys: Keys,
    limiter: Limiter,
    apns: Option<Apns>,
    fcm: Option<Fcm>,
}

impl Relay {
    pub fn new(config: &Config) -> anyhow::Result<Self> {
        Ok(Self {
            keys: Keys::new(&config.secret, &config.revoked),
            limiter: Limiter::new(config.per_minute, Duration::from_secs(60)),
            apns: config.apns.as_ref().map(Apns::new).transpose()?,
            fcm: config.fcm.as_ref().map(Fcm::new).transpose()?,
        })
    }
}

pub fn router(relay: Arc<Relay>) -> Router {
    Router::new()
        .route(PUSH_PATH, post(push))
        .route("/livez", get(|| async { "ok" }))
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
        .with_state(relay)
}

fn unreachable(service: &str, error: reqwest::Error) -> String {
    let error = error.without_url();
    let mut text = format!("{service} unreachable: {error}");
    let mut source = std::error::Error::source(&error);
    while let Some(inner) = source {
        text.push_str(&format!(": {inner}"));
        source = inner.source();
    }
    text
}

async fn send_once_more(request: reqwest::RequestBuilder) -> reqwest::Result<reqwest::Response> {
    let again = request.try_clone();
    match (request.send().await, again) {
        (Err(_), Some(again)) => again.send().await,
        (sent, _) => sent,
    }
}

fn answer(code: StatusCode, status: RelayStatus) -> Response {
    (code, Json(RelayAnswer { status })).into_response()
}

fn server_of(relay: &Relay, headers: &HeaderMap) -> Option<String> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    relay.keys.server(value.strip_prefix("Bearer ")?)
}

async fn push(
    State(relay): State<Arc<Relay>>,
    headers: HeaderMap,
    Json(push): Json<RelayPush>,
) -> Response {
    let Some(server) = server_of(&relay, &headers) else {
        return answer(StatusCode::UNAUTHORIZED, RelayStatus::Unauthorized);
    };
    if !push.is_well_formed() {
        return answer(StatusCode::BAD_REQUEST, RelayStatus::Invalid);
    }
    if let Err(wait) = relay.limiter.allow(&server) {
        let mut response = answer(StatusCode::TOO_MANY_REQUESTS, RelayStatus::Limited);
        if let Ok(value) = HeaderValue::from_str(&wait.as_secs().max(1).to_string()) {
            response.headers_mut().insert(header::RETRY_AFTER, value);
        }
        return response;
    }
    let outcome = match push.platform {
        Platform::Apns => match &relay.apns {
            Some(apns) => apns.send(&push).await,
            None => return answer(StatusCode::SERVICE_UNAVAILABLE, RelayStatus::Unavailable),
        },
        Platform::Fcm => match &relay.fcm {
            Some(fcm) => fcm.send(&push).await,
            None => return answer(StatusCode::SERVICE_UNAVAILABLE, RelayStatus::Unavailable),
        },
    };
    let kind = match push.kind {
        PushKind::Message => "message",
        PushKind::Ring => "ring",
    };
    match outcome {
        Outcome::Sent => {
            tracing::info!(server = %server, platform = ?push.platform, kind, "sent");
            answer(StatusCode::OK, RelayStatus::Sent)
        }
        Outcome::Gone => {
            tracing::info!(server = %server, platform = ?push.platform, kind, "token gone");
            answer(StatusCode::GONE, RelayStatus::Gone)
        }
        Outcome::Failed(reason) => {
            tracing::warn!(server = %server, platform = ?push.platform, kind, reason, "not sent");
            answer(StatusCode::BAD_GATEWAY, RelayStatus::Failed)
        }
    }
}
