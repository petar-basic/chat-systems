#![allow(dead_code)]

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::ws::Message;
use axum::http::{header, Request, StatusCode};
use axum::Router;
use chrono::Utc;
use serde_json::{json, Value};
use sqlx::PgPool;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::tcp::OwnedReadHalf;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tower::ServiceExt;
use uuid::Uuid;

use shared_common::session_keys::{SigningKeys, VerifyingKeys, TEST_SIGNING_KEYS};

use crate::connection_manager::ConnectionManager;
use crate::{build_app, AppState};

pub fn signing_keys() -> SigningKeys {
    SigningKeys::parse(TEST_SIGNING_KEYS).expect("test signing keys")
}

pub fn gateway_keys() -> VerifyingKeys {
    VerifyingKeys::parse(&signing_keys().verifying().listing()).expect("public keys")
}

pub async fn redis_conn() -> redis::aio::ConnectionManager {
    let url = std::env::var("REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:6379".into());
    let client = redis::Client::open(url).expect("redis client");
    redis::aio::ConnectionManager::new(client)
        .await
        .expect("redis connect")
}

pub async fn manager(pool: PgPool) -> Arc<ConnectionManager> {
    Arc::new(ConnectionManager::new(pool, redis_conn().await))
}

pub async fn manager_with_huddle_limit(pool: PgPool, limit: usize) -> Arc<ConnectionManager> {
    Arc::new(ConnectionManager::new(pool, redis_conn().await).with_huddle_limit(limit))
}

pub async fn manager_holding_leaves(
    pool: PgPool,
    grace: Duration,
    held_leaves_key: &str,
) -> Arc<ConnectionManager> {
    Arc::new(
        ConnectionManager::new(pool, redis_conn().await).holding_leaves(grace, held_leaves_key),
    )
}

pub async fn manager_forgetting_sockets(
    pool: PgPool,
    grace: Duration,
    held_leaves_key: &str,
    socket_lifetime: Duration,
) -> Arc<ConnectionManager> {
    Arc::new(
        ConnectionManager::new(pool, redis_conn().await)
            .holding_leaves(grace, held_leaves_key)
            .forgetting_sockets_after(socket_lifetime),
    )
}

pub fn app(cm: Arc<ConnectionManager>) -> Router {
    build_app(AppState {
        apps: Arc::new(crate::app_socket::AppSockets::new(cm.db().clone())),
        cm,
        jwt_public_keys: gateway_keys(),
        consumer_heartbeat: Arc::new(std::sync::atomic::AtomicI64::new(crate::now_unix())),
        cors_origins: "http://localhost".to_string(),
        app_origins: shared_common::cors::APP_ORIGINS.to_string(),
    })
}

pub fn fake_conn(cm: &ConnectionManager, user_id: Uuid) -> (Uuid, mpsc::Receiver<Message>) {
    let conn_id = Uuid::new_v4();
    let (tx, rx) = mpsc::channel::<Message>(256);
    cm.add_connection(conn_id, user_id, None, tx);
    (conn_id, rx)
}

pub async fn fall_behind(cm: &ConnectionManager, user_id: Uuid) {
    fall_behind_by(cm, user_id, "{}").await;
}

pub async fn fall_behind_by(cm: &ConnectionManager, user_id: Uuid, frame: &str) {
    for _ in 0..=crate::connection_manager::WRITER_CHANNEL_CAP {
        cm.send_to_user(
            crate::connection_manager::Audience::Everyone,
            user_id,
            frame,
        )
        .await;
    }
}

pub fn a_frame_too_large_to_buffer() -> String {
    "x".repeat(64 * 1024)
}

pub async fn serve(cm: Arc<ConnectionManager>) -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind the gateway");
    let address = listener.local_addr().expect("gateway address");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app(cm)).await;
    });
    address
}

pub async fn open_socket(gateway: std::net::SocketAddr, user_id: Uuid) -> TcpStream {
    let mut socket = TcpStream::connect(gateway)
        .await
        .expect("connect to the gateway");
    let upgrade = format!(
        "GET /ws/v1 HTTP/1.1\r\nHost: localhost\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
         Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Origin: http://localhost\r\nCookie: access_token={}\r\n\r\n",
        mint_token(user_id, "access")
    );
    socket
        .write_all(upgrade.as_bytes())
        .await
        .expect("ask for the upgrade");
    let mut answer = Vec::new();
    while !answer.ends_with(b"\r\n\r\n") {
        answer.push(socket.read_u8().await.expect("read the upgrade answer"));
    }
    assert!(
        answer.starts_with(b"HTTP/1.1 101"),
        "the gateway takes the socket, got: {}",
        String::from_utf8_lossy(&answer)
    );
    socket
}

pub async fn say(socket: &mut TcpStream, frame: &Value) {
    let text = frame.to_string();
    assert!(text.len() < 126, "one short frame, got: {text}");
    let mut bytes = vec![0x81, 0x80 | text.len() as u8, 0, 0, 0, 0];
    bytes.extend_from_slice(text.as_bytes());
    socket.write_all(&bytes).await.expect("send a frame");
}

pub async fn closed_by_the_gateway(socket: &mut TcpStream, within: Duration) -> bool {
    let mut unread = [0u8; 4096];
    tokio::time::timeout(within, async {
        while matches!(socket.read(&mut unread).await, Ok(read) if read > 0) {}
    })
    .await
    .is_ok()
}

async fn frame_from_the_gateway(socket: &mut TcpStream) -> Option<(u8, Vec<u8>)> {
    let opcode = socket.read_u8().await.ok()? & 0x0f;
    let length = match socket.read_u8().await.ok()? & 0x7f {
        126 => u64::from(socket.read_u16().await.ok()?),
        127 => socket.read_u64().await.ok()?,
        short => u64::from(short),
    };
    let mut payload = vec![0u8; usize::try_from(length).ok()?];
    socket.read_exact(&mut payload).await.ok()?;
    Some((opcode, payload))
}

pub async fn greeted_by_the_gateway(socket: &mut TcpStream) {
    let (_, payload) = tokio::time::timeout(Duration::from_secs(5), frame_from_the_gateway(socket))
        .await
        .ok()
        .flatten()
        .expect("the gateway greets the socket");
    let first: Value = serde_json::from_slice(&payload).expect("a json frame");
    assert_eq!(
        first["type"], "hello",
        "the socket's task says hello once it serves the socket"
    );
}

pub struct GatewayClose {
    pub code: u16,
    pub frames_before: usize,
}

pub async fn close_frame_from_the_gateway(
    socket: &mut TcpStream,
    within: Duration,
) -> Option<GatewayClose> {
    tokio::time::timeout(within, async {
        let mut frames_before = 0;
        loop {
            let (opcode, payload) = frame_from_the_gateway(socket).await?;
            if opcode == 0x8 {
                let code = u16::from_be_bytes(payload.get(..2)?.try_into().ok()?);
                return Some(GatewayClose {
                    code,
                    frames_before,
                });
            }
            frames_before += 1;
        }
    })
    .await
    .ok()
    .flatten()
}

pub fn next_json(rx: &mut mpsc::Receiver<Message>) -> Option<Value> {
    match rx.try_recv() {
        Ok(Message::Text(t)) => serde_json::from_str(&t).ok(),
        _ => None,
    }
}

pub fn drain_json(rx: &mut mpsc::Receiver<Message>) -> Vec<Value> {
    let mut out = Vec::new();
    while let Ok(msg) = rx.try_recv() {
        if let Message::Text(t) = msg {
            if let Ok(v) = serde_json::from_str(&t) {
                out.push(v);
            }
        }
    }
    out
}

pub async fn seed_user(pool: &PgPool) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO users (id, email, status) VALUES ($1, $2, 'active'::user_status)")
        .bind(id)
        .bind(format!("{id}@test.local"))
        .execute(pool)
        .await
        .expect("seed user");
    id
}

pub async fn seed_workspace(pool: &PgPool, owner: Uuid) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO workspaces (id, name, slug, owner_id) VALUES ($1, $2, $3, $4)")
        .bind(id)
        .bind("WS")
        .bind(format!("ws-{id}"))
        .bind(owner)
        .execute(pool)
        .await
        .expect("seed workspace");
    id
}

pub async fn add_ws_member(pool: &PgPool, ws: Uuid, user: Uuid) {
    sqlx::query(
        "INSERT INTO workspace_members (workspace_id, user_id, role) \
         VALUES ($1, $2, 'member'::workspace_role) ON CONFLICT DO NOTHING",
    )
    .bind(ws)
    .bind(user)
    .execute(pool)
    .await
    .expect("add ws member");
}

pub async fn seed_channel(pool: &PgPool, ws: Uuid, creator: Uuid) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO channels (id, workspace_id, name, channel_type, created_by) \
         VALUES ($1, $2, $3, 'public'::channel_type, $4)",
    )
    .bind(id)
    .bind(ws)
    .bind(format!("channel-{}", &id.simple().to_string()[..8]))
    .bind(creator)
    .execute(pool)
    .await
    .expect("seed channel");
    id
}

pub async fn add_ch_member(pool: &PgPool, ch: Uuid, user: Uuid) {
    sqlx::query(
        "INSERT INTO channel_members (channel_id, user_id, role) \
         VALUES ($1, $2, 'member'::channel_role) ON CONFLICT DO NOTHING",
    )
    .bind(ch)
    .bind(user)
    .execute(pool)
    .await
    .expect("add ch member");
}

pub async fn seed_member_in_channel(pool: &PgPool) -> (Uuid, Uuid, Uuid) {
    let user = seed_user(pool).await;
    let ws = seed_workspace(pool, user).await;
    add_ws_member(pool, ws, user).await;
    let ch = seed_channel(pool, ws, user).await;
    add_ch_member(pool, ch, user).await;
    (user, ws, ch)
}

pub async fn seed_huddle(
    pool: &PgPool,
    ws: Uuid,
    channel: Option<Uuid>,
    initiator: Uuid,
    partner: Option<Uuid>,
) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO huddle_sessions (id, workspace_id, channel_id, dm_partner_id, initiated_by) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(id)
    .bind(ws)
    .bind(channel)
    .bind(partner)
    .bind(initiator)
    .execute(pool)
    .await
    .expect("seed huddle");
    id
}

pub async fn invite_to_huddle(pool: &PgPool, huddle: Uuid, user: Uuid, by: Uuid) {
    sqlx::query("INSERT INTO huddle_invites (huddle_id, user_id, invited_by) VALUES ($1, $2, $3)")
        .bind(huddle)
        .bind(user)
        .bind(by)
        .execute(pool)
        .await
        .expect("invite to huddle");
}

pub fn mint_token(sub: Uuid, token_type: &str) -> String {
    let exp = (Utc::now() + chrono::Duration::hours(1)).timestamp();
    let claims = json!({ "sub": sub, "exp": exp, "token_type": token_type });
    signing_keys().encode(&claims).expect("mint token")
}

pub fn cookie_header(token: &str) -> axum::http::HeaderMap {
    let mut h = axum::http::HeaderMap::new();
    h.insert(
        header::COOKIE,
        format!("access_token={token}").parse().unwrap(),
    );
    h
}

pub fn protocol_header(token: &str) -> axum::http::HeaderMap {
    let mut h = axum::http::HeaderMap::new();
    h.insert(
        header::SEC_WEBSOCKET_PROTOCOL,
        format!("bearer, {token}").parse().unwrap(),
    );
    h
}

pub async fn get_status(app: &Router, uri: &str) -> StatusCode {
    let req = Request::builder()
        .method("GET")
        .uri(uri)
        .body(Body::empty())
        .unwrap();
    app.clone().oneshot(req).await.unwrap().status()
}

pub async fn ws_upgrade_status(app: &Router, token: Option<&str>) -> StatusCode {
    ws_upgrade_status_with_origin(app, token, Some("http://localhost")).await
}

pub async fn ws_upgrade_status_with_origin(
    app: &Router,
    token: Option<&str>,
    origin: Option<&str>,
) -> StatusCode {
    let mut builder = Request::builder()
        .method("GET")
        .uri("/ws/v1")
        .header(header::CONNECTION, "upgrade")
        .header(header::UPGRADE, "websocket")
        .header("sec-websocket-version", "13")
        .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==");
    if let Some(o) = origin {
        builder = builder.header(header::ORIGIN, o);
    }
    if let Some(t) = token {
        builder = builder.header(header::COOKIE, format!("access_token={t}"));
    }
    let resp = app
        .clone()
        .oneshot(builder.body(Body::empty()).unwrap())
        .await
        .unwrap();
    resp.status()
}

pub async fn settle() {
    tokio::time::sleep(Duration::from_millis(20)).await;
}

pub async fn refusing_redis() -> redis::aio::ConnectionManager {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a refusing redis");
    let port = listener.local_addr().expect("local address").port();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            tokio::spawn(refuse_every_command(socket));
        }
    });
    let client = redis::Client::open(format!("redis://127.0.0.1:{port}")).expect("redis client");
    redis::aio::ConnectionManager::new(client)
        .await
        .expect("connect to the refusing redis")
}

async fn refuse_every_command(socket: TcpStream) {
    let (read, mut write) = socket.into_split();
    let mut read = BufReader::new(read);
    while let Some(command) = next_command(&mut read).await {
        let reply: &[u8] = if command.eq_ignore_ascii_case("CLIENT") {
            b"+OK\r\n"
        } else {
            b"-OOM command not allowed when used memory > 'maxmemory'.\r\n"
        };
        if write.write_all(reply).await.is_err() {
            return;
        }
    }
}

async fn next_command(read: &mut BufReader<OwnedReadHalf>) -> Option<String> {
    let parts = resp_length(read, '*').await?;
    let mut name = None;
    for _ in 0..parts {
        let length = resp_length(read, '$').await?;
        let mut part = vec![0u8; length + 2];
        read.read_exact(&mut part).await.ok()?;
        part.truncate(length);
        name.get_or_insert_with(|| String::from_utf8_lossy(&part).into_owned());
    }
    name
}

async fn resp_length(read: &mut BufReader<OwnedReadHalf>, marker: char) -> Option<usize> {
    let mut line = String::new();
    if read.read_line(&mut line).await.ok()? == 0 {
        return None;
    }
    line.trim_end().strip_prefix(marker)?.parse().ok()
}
