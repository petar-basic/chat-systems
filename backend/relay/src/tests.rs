use std::sync::{Arc, Mutex};

use aws_lc_rs::encoding::AsDer;
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::rsa::KeySize;
use aws_lc_rs::signature::{EcdsaKeyPair, RsaKeyPair, ECDSA_P256_SHA256_ASN1_SIGNING};
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Request, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde_json::{json, Value};
use shared_common::push_relay::PUSH_PATH;
use tower::ServiceExt;

use crate::config::{ApnsConfig, Config, FcmConfig, ServiceAccount};
use crate::{router, Relay};

const SECRET: &[u8] = b"a relay secret that is long enough";

#[derive(Clone, Debug)]
struct Seen {
    path: String,
    headers: HeaderMap,
    body: String,
}

#[derive(Clone, Default)]
struct Upstream {
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Upstream {
    fn record(&self, path: String, headers: HeaderMap, body: String) {
        self.seen.lock().unwrap().push(Seen {
            path,
            headers,
            body,
        });
    }

    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

async fn fake_apns(
    State(up): State<Upstream>,
    Path(token): Path<String>,
    headers: HeaderMap,
    body: String,
) -> (StatusCode, Json<Value>) {
    up.record(format!("/3/device/{token}"), headers, body);
    match token.as_str() {
        "dead" => (StatusCode::GONE, Json(json!({ "reason": "Unregistered" }))),
        "baddevice" => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "reason": "BadDeviceToken" })),
        ),
        "busy" => (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({ "reason": "TooManyRequests" })),
        ),
        _ => (StatusCode::OK, Json(json!({}))),
    }
}

async fn fake_google_token(
    State(up): State<Upstream>,
    headers: HeaderMap,
    body: String,
) -> Json<Value> {
    up.record("/token".into(), headers, body);
    Json(json!({ "access_token": "access-from-google", "expires_in": 3600 }))
}

async fn fake_fcm(
    State(up): State<Upstream>,
    Path(project): Path<String>,
    headers: HeaderMap,
    body: String,
) -> (StatusCode, Json<Value>) {
    let token = serde_json::from_str::<Value>(&body).unwrap()["message"]["fid"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    up.record(
        format!("/v1/projects/{project}/messages:send"),
        headers,
        body,
    );
    let refused = |code: StatusCode, status: &str, message: &str| {
        (
            code,
            Json(
                json!({ "error": { "code": code.as_u16(), "status": status, "message": message } }),
            ),
        )
    };
    match token.as_str() {
        "dead" => refused(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "Requested entity was not found.",
        ),
        "invalid" => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": {
                "code": 400,
                "status": "INVALID_ARGUMENT",
                "message": "Request contains an invalid argument.",
                "details": [{
                    "@type": "type.googleapis.com/google.rpc.BadRequest",
                    "fieldViolations": [{ "field": "message.fid", "description": "Invalid FID" }],
                }],
            } })),
        ),
        "badpayload" => refused(
            StatusCode::BAD_REQUEST,
            "INVALID_ARGUMENT",
            "Invalid value at 'message.data'",
        ),
        _ => (
            StatusCode::OK,
            Json(json!({ "name": "projects/p/messages/1" })),
        ),
    }
}

async fn serve(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("http://{address}")
}

fn pem(der: &[u8]) -> String {
    let body = STANDARD.encode(der);
    let lines: Vec<&str> = body
        .as_bytes()
        .chunks(64)
        .map(|chunk| std::str::from_utf8(chunk).unwrap())
        .collect();
    format!(
        "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
        lines.join("\n")
    )
}

fn apns_key() -> Vec<u8> {
    let document =
        EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &SystemRandom::new())
            .unwrap();
    pem(document.as_ref()).into_bytes()
}

fn google_key() -> String {
    let pair = RsaKeyPair::generate(KeySize::Rsa2048).unwrap();
    let der = AsDer::<aws_lc_rs::encoding::Pkcs8V1Der>::as_der(&pair).unwrap();
    pem(der.as_ref())
}

struct Harness {
    relay: Arc<Relay>,
    key: String,
    apns: Upstream,
    fcm: Upstream,
}

async fn harness(per_minute: u64) -> Harness {
    let apns = Upstream::default();
    let fcm = Upstream::default();
    let apns_url = serve(
        Router::new()
            .route("/3/device/{token}", post(fake_apns))
            .with_state(apns.clone()),
    )
    .await;
    let fcm_url = serve(
        Router::new()
            .route("/token", post(fake_google_token))
            .route("/v1/projects/{project}/messages:send", post(fake_fcm))
            .with_state(fcm.clone()),
    )
    .await;
    let config = Config {
        port: 0,
        secret: SECRET.to_vec(),
        revoked: Vec::new(),
        per_minute,
        apns: Some(ApnsConfig {
            endpoint: apns_url,
            key_pem: apns_key(),
            key_id: "KEY123".into(),
            team_id: "TEAM456".into(),
            topic: "com.chatsystems.mobile".into(),
        }),
        fcm: Some(FcmConfig {
            endpoint: fcm_url.clone(),
            account: ServiceAccount {
                project_id: "chat-systems-test".into(),
                client_email: "relay@chat-systems-test.iam.gserviceaccount.com".into(),
                private_key: google_key(),
                token_uri: format!("{fcm_url}/token"),
            },
        }),
    };
    let relay = Arc::new(Relay::new(&config).unwrap());
    let key = relay.keys.issue();
    Harness {
        relay,
        key,
        apns,
        fcm,
    }
}

async fn push(relay: &Arc<Relay>, key: Option<&str>, body: Value) -> (StatusCode, Value) {
    let mut request = Request::post(PUSH_PATH).header("content-type", "application/json");
    if let Some(key) = key {
        request = request.header("authorization", format!("Bearer {key}"));
    }
    let response = router(relay.clone())
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn body(platform: &str, token: &str, kind: &str) -> Value {
    json!({
        "platform": platform,
        "token": token,
        "kind": kind,
        "key_id": "phone-key-1",
        "payload": "c2VhbGVkLWJ5LXRoZS1zZXJ2ZXI",
    })
}

#[tokio::test]
async fn a_message_reaches_apns_as_an_alert_the_phone_decrypts() {
    let h = harness(100).await;
    let (status, answer) = push(&h.relay, Some(&h.key), body("apns", "abc123", "message")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer["status"], "sent");

    let seen = h.apns.seen();
    assert_eq!(seen.len(), 1);
    let request = &seen[0];
    assert_eq!(request.path, "/3/device/abc123");
    assert_eq!(request.headers["apns-push-type"], "alert");
    assert_eq!(request.headers["apns-topic"], "com.chatsystems.mobile");
    assert_eq!(request.headers["apns-priority"], "10");
    let bearer = request.headers["authorization"]
        .to_str()
        .unwrap()
        .strip_prefix("Bearer ")
        .unwrap();
    let header = jsonwebtoken::decode_header(bearer).unwrap();
    assert_eq!(header.alg, jsonwebtoken::Algorithm::ES256);
    assert_eq!(header.kid.as_deref(), Some("KEY123"));

    let sent: Value = serde_json::from_str(&request.body).unwrap();
    assert_eq!(sent["aps"]["mutable-content"], 1);
    assert_eq!(sent["k"], "phone-key-1");
    assert_eq!(sent["e"], "c2VhbGVkLWJ5LXRoZS1zZXJ2ZXI");
}

#[tokio::test]
async fn a_ring_goes_to_apns_as_a_voip_push() {
    let h = harness(100).await;
    let (status, _) = push(&h.relay, Some(&h.key), body("apns", "abc123", "ring")).await;
    assert_eq!(status, StatusCode::OK);
    let request = &h.apns.seen()[0];
    assert_eq!(request.headers["apns-push-type"], "voip");
    assert_eq!(request.headers["apns-topic"], "com.chatsystems.mobile.voip");
    let sent: Value = serde_json::from_str(&request.body).unwrap();
    assert!(sent.get("aps").is_none());
    assert_eq!(sent["e"], "c2VhbGVkLWJ5LXRoZS1zZXJ2ZXI");
}

#[tokio::test]
async fn a_token_apns_calls_dead_is_reported_gone() {
    let h = harness(100).await;
    for token in ["dead", "baddevice"] {
        let (status, answer) = push(&h.relay, Some(&h.key), body("apns", token, "message")).await;
        assert_eq!(status, StatusCode::GONE, "{token}");
        assert_eq!(answer["status"], "gone");
    }
    let (status, answer) = push(&h.relay, Some(&h.key), body("apns", "busy", "message")).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(answer["status"], "failed");
}

#[tokio::test]
async fn a_message_reaches_fcm_as_high_priority_data_only() {
    let h = harness(100).await;
    let (status, _) = push(
        &h.relay,
        Some(&h.key),
        body("fcm", "fcm-token-1", "message"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = push(&h.relay, Some(&h.key), body("fcm", "fcm-token-2", "ring")).await;
    assert_eq!(status, StatusCode::OK);

    let seen = h.fcm.seen();
    let grants: Vec<&Seen> = seen.iter().filter(|s| s.path == "/token").collect();
    assert_eq!(grants.len(), 1, "the access token is reused");
    assert!(grants[0]
        .body
        .contains("grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer"));

    let sends: Vec<&Seen> = seen.iter().filter(|s| s.path != "/token").collect();
    assert_eq!(sends.len(), 2);
    assert_eq!(
        sends[0].path,
        "/v1/projects/chat-systems-test/messages:send"
    );
    assert_eq!(
        sends[0].headers["authorization"],
        "Bearer access-from-google"
    );
    let message: Value = serde_json::from_str(&sends[0].body).unwrap();
    let message = &message["message"];
    assert_eq!(message["fid"], "fcm-token-1");
    assert!(message.get("token").is_none());
    assert!(message.get("notification").is_none());
    assert_eq!(message["android"]["priority"], "HIGH");
    assert_eq!(message["android"]["ttl"], "900s");
    assert_eq!(message["data"]["t"], "message");
    assert_eq!(message["data"]["k"], "phone-key-1");
    assert_eq!(message["data"]["e"], "c2VhbGVkLWJ5LXRoZS1zZXJ2ZXI");

    let ring: Value = serde_json::from_str(&sends[1].body).unwrap();
    assert_eq!(ring["message"]["data"]["t"], "ring");
    assert_eq!(ring["message"]["android"]["ttl"], "60s");
}

#[tokio::test]
async fn only_a_token_fcm_disowns_is_reported_gone() {
    let h = harness(100).await;
    for token in ["dead", "invalid"] {
        let (status, _) = push(&h.relay, Some(&h.key), body("fcm", token, "message")).await;
        assert_eq!(status, StatusCode::GONE, "{token}");
    }
    let (status, _) = push(&h.relay, Some(&h.key), body("fcm", "badpayload", "message")).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
}

#[tokio::test]
async fn a_server_without_a_valid_key_is_turned_away() {
    let h = harness(100).await;
    let (status, answer) = push(&h.relay, None, body("apns", "abc123", "message")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(answer["status"], "unauthorized");
    let other = crate::keys::Keys::new(b"another relay secret, also long", &[]).issue();
    let (status, _) = push(&h.relay, Some(&other), body("apns", "abc123", "message")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(h.apns.seen().is_empty());
}

#[tokio::test]
async fn a_malformed_push_is_refused_before_it_leaves() {
    let h = harness(100).await;
    let (status, answer) = push(
        &h.relay,
        Some(&h.key),
        body("apns", "../../3/device/x", "message"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(answer["status"], "invalid");
    assert!(h.apns.seen().is_empty());
}

#[tokio::test]
async fn each_server_is_held_to_its_rate() {
    let h = harness(2).await;
    for _ in 0..2 {
        let (status, _) = push(&h.relay, Some(&h.key), body("apns", "abc123", "message")).await;
        assert_eq!(status, StatusCode::OK);
    }
    let request = Request::post(PUSH_PATH)
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {}", h.key))
        .body(Body::from(body("apns", "abc123", "message").to_string()))
        .unwrap();
    let response = router(h.relay.clone()).oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(response.headers().contains_key("retry-after"));

    let other = h.relay.keys.issue();
    let (status, _) = push(&h.relay, Some(&other), body("apns", "abc123", "message")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(h.apns.seen().len(), 3);
}

#[tokio::test]
async fn a_platform_the_relay_has_no_credentials_for_is_unavailable() {
    let config = Config {
        port: 0,
        secret: SECRET.to_vec(),
        revoked: Vec::new(),
        per_minute: 10,
        apns: None,
        fcm: None,
    };
    let relay = Arc::new(Relay::new(&config).unwrap());
    let key = relay.keys.issue();
    let (status, answer) = push(&relay, Some(&key), body("fcm", "abc", "message")).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(answer["status"], "unavailable");
}
