#![allow(dead_code)]

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};
use std::sync::Arc;
use tower::ServiceExt;
use uuid::Uuid;

use crate::auth::service::AuthService;
use crate::config::AppConfig;
use crate::state::AppState;
use crate::workspace::models::{ChannelRole, ChannelType, WorkspaceRole};
use crate::{build_app, build_state};

pub const PASSWORD: &str = "password123";

pub const LEGACY_JWT_SECRET: &str = "integration-test-secret-key-0123456789-abcdef";

pub const NEXT_SECRETS_KEY: &str = "next:bmV4dC1zZWNyZXRzLWtleS0wMTIzNDU2Nzg5YWJjZGU=";

pub fn rotated_keyring() -> crate::sealed::Keyring {
    crate::sealed::Keyring::parse(&format!(
        "{NEXT_SECRETS_KEY},{}",
        crate::config::TEST_SECRETS_KEYS
    ))
    .expect("rotated keyring")
}

pub fn sealed_the_3_7_way(jwt_secret: &str, purpose: &str, plaintext: &str) -> (Vec<u8>, Vec<u8>) {
    use chacha20poly1305::aead::{Aead, KeyInit};
    use sha2::Digest;
    let key: [u8; 32] = sha2::Sha256::digest(format!("{purpose}:{jwt_secret}")).into();
    let nonce = [9u8; 12];
    let ciphertext = chacha20poly1305::ChaCha20Poly1305::new(&key.into())
        .encrypt(&nonce.into(), plaintext.as_bytes())
        .expect("seal");
    (ciphertext, nonce.to_vec())
}

pub fn test_config() -> AppConfig {
    AppConfig {
        port: 0,
        database_url: "postgres://unused/in/tests".into(),
        redis_url: std::env::var("REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:6379".into()),
        legacy_jwt_secret: Some(LEGACY_JWT_SECRET.into()),
        public_url: "http://localhost".into(),
        cors_origins: "http://localhost".into(),
        app_origins: shared_common::cors::APP_ORIGINS.into(),
        local_storage_path: std::env::temp_dir()
            .join(format!("chatsys-test-{}", Uuid::new_v4()))
            .to_string_lossy()
            .into_owned(),
        s3_endpoint: "http://localhost:9000".into(),
        s3_region: "us-east-1".into(),
        s3_bucket: "test".into(),
        s3_access_key: "test".into(),
        s3_secret_key: "test".into(),
        stun_urls: "stun:stun.l.google.com:19302".into(),
        livekit_url: "wss://sfu.example.com".into(),
        livekit_api_key: "APItest".into(),
        livekit_api_secret: "t".repeat(32),
        max_upload_bytes: 4096,
        ..AppConfig::for_tests()
    }
}

pub fn without_livekit() -> AppConfig {
    AppConfig {
        livekit_url: String::new(),
        livekit_api_key: String::new(),
        livekit_api_secret: String::new(),
        ..test_config()
    }
}

pub async fn app_and_state(pool: sqlx::PgPool) -> (Router, Arc<AppState>) {
    app_and_state_with(pool, test_config()).await
}

pub async fn app_and_state_with(pool: sqlx::PgPool, config: AppConfig) -> (Router, Arc<AppState>) {
    let state = build_state(pool, config).await.expect("build_state");
    let app = build_app(state.clone());
    (app, state)
}

pub async fn wait_until_blocked(pool: &sqlx::PgPool, waiting: i64) {
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        loop {
            let blocked: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM pg_stat_activity \
                  WHERE datname = current_database() AND wait_event_type = 'Lock'",
            )
            .fetch_one(pool)
            .await
            .expect("read pg_stat_activity");
            if blocked >= waiting {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("the other connections wait on a lock");
}

pub async fn dispatch_due(state: &AppState) -> usize {
    crate::scheduled::executor::Dispatcher::default()
        .pass(state, std::time::Instant::now())
        .await
}

pub fn unique_email(prefix: &str) -> String {
    format!("{prefix}-{}@test.local", Uuid::new_v4())
}

/// Every seeded account uses the same password, and Argon2 costs tens of
/// milliseconds by design. Hashing it once per process takes that cost out of
/// several hundred tests.
async fn seeded_password_hash() -> &'static str {
    static HASH: tokio::sync::OnceCell<String> = tokio::sync::OnceCell::const_new();
    HASH.get_or_init(|| async { AuthService::hash_password(PASSWORD).await.expect("hash") })
        .await
}

pub async fn seed_user(state: &AppState, email: &str, is_admin: bool) -> Uuid {
    let hash = seeded_password_hash().await;
    let user = state
        .auth_service
        .repo()
        .create(email, Some(hash), Some("Test User"), is_admin)
        .await
        .expect("create user");
    state
        .auth_service
        .repo()
        .activate(user.id, hash, "Test User")
        .await
        .expect("activate user");
    user.id
}

pub async fn seed(state: &AppState, prefix: &str, is_admin: bool) -> (Uuid, String) {
    let email = unique_email(prefix);
    let id = seed_user(state, &email, is_admin).await;
    (id, email)
}

pub async fn seed_and_login(
    app: &Router,
    state: &AppState,
    prefix: &str,
    is_admin: bool,
) -> (Uuid, String, String) {
    let (id, email) = seed(state, prefix, is_admin).await;
    let token = login(app, &email, PASSWORD).await;
    (id, email, token)
}

pub async fn seed_workspace(state: &AppState, owner_id: Uuid, name: &str) -> Uuid {
    state
        .workspace_service
        .create_workspace(name, None, owner_id)
        .await
        .expect("create workspace")
        .id
}

pub async fn email_invite(
    state: &AppState,
    ws_id: Uuid,
    invited_by: Uuid,
    invitee: Uuid,
    email: &str,
    role: WorkspaceRole,
) -> (Uuid, String) {
    let expires_at = chrono::Utc::now() + chrono::Duration::days(7);
    let guest = (role == WorkspaceRole::Guest).then_some(crate::workspace::models::GuestTerms {
        kind: crate::workspace::models::GuestKind::Multi,
        until: None,
        invited_by: Some(invited_by),
    });
    let mut conn = state.pool.acquire().await.expect("connection");
    let invite = crate::workspace::repo::WorkspaceRepo::create_invite_in(
        &mut conn,
        crate::workspace::repo::NewInvite {
            workspace_id: ws_id,
            created_by: invited_by,
            email: Some(email),
            role: &role,
            token: &Uuid::new_v4().simple().to_string(),
            max_uses: 1,
            expires_at,
            guest,
            requested_by: None,
        },
    )
    .await
    .expect("create invite");
    let token = state
        .auth_service
        .issue_invite_link(invitee, invite.id)
        .await
        .expect("invite link");
    (invite.id, token)
}

pub async fn add_ws_member(state: &AppState, ws_id: Uuid, user_id: Uuid, role: &str) {
    sqlx::query(
        "INSERT INTO workspace_members (workspace_id, user_id, role, guest_kind) \
         VALUES ($1, $2, $3::workspace_role, CASE WHEN $3 = 'guest' THEN 'multi'::guest_kind END) \
         ON CONFLICT (workspace_id, user_id) \
         DO UPDATE SET role = EXCLUDED.role, guest_kind = EXCLUDED.guest_kind, guest_until = NULL",
    )
    .bind(ws_id)
    .bind(user_id)
    .bind(role)
    .execute(&state.pool)
    .await
    .expect("add ws member");
}

pub async fn seed_channel(
    state: &AppState,
    ws_id: Uuid,
    creator: Uuid,
    name: &str,
    private: bool,
) -> Uuid {
    let ty = if private {
        ChannelType::Private
    } else {
        ChannelType::Public
    };
    let ch = state
        .workspace_service
        .repo()
        .create_channel(ws_id, name, &ty, None, creator, false)
        .await
        .expect("create channel");
    let _ = state
        .workspace_service
        .repo()
        .add_channel_member(ch.id, creator, &ChannelRole::Admin)
        .await;
    ch.id
}

pub async fn login(app: &Router, email: &str, password: &str) -> String {
    let (status, body) = send(
        app,
        "POST",
        "/api/v1/auth/login",
        None,
        Some(json!({ "email": email, "password": password })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "login should succeed: {body:?}");
    body["access_token"]
        .as_str()
        .expect("access_token in login response")
        .to_string()
}

pub async fn send(
    app: &Router,
    method: &str,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    send_with_header(app, method, uri, token, body, None).await
}

pub async fn send_with_header(
    app: &Router,
    method: &str,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
    extra: Option<(header::HeaderName, &str)>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some((name, value)) = extra {
        builder = builder.header(name, value);
    }
    if let Some(t) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    let request = match body {
        Some(b) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&b).unwrap()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    };

    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let value: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value)
}

pub fn urlencode(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

pub async fn seed_message(state: &AppState, channel: Uuid, author: Uuid, content: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO messages (channel_id, user_id, content) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(channel)
    .bind(author)
    .bind(content)
    .fetch_one(&state.pool)
    .await
    .expect("seed message")
}

pub async fn without_table<T>(
    state: &AppState,
    table: &str,
    work: impl std::future::Future<Output = T>,
) -> T {
    let rename = |from: String, to: String| async move {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "ALTER TABLE {from} RENAME TO {to}"
        )))
        .execute(&state.pool)
        .await
        .expect("rename a table");
    };
    let away = format!("{table}_away");
    rename(table.to_string(), away.clone()).await;
    let outcome = work.await;
    rename(away, table.to_string()).await;
    outcome
}
