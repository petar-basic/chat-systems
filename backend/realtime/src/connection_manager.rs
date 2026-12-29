use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};

use axum::extract::ws::{CloseFrame, Message};
use dashmap::DashMap;
use redis::AsyncCommands;
use sqlx::PgPool;
use tokio::sync::{mpsc, oneshot};
use tracing::warn;
use uuid::Uuid;

use shared_common::huddle_access::HuddleSeat;
use shared_events::frames::Presence;

pub const WRITER_CHANNEL_CAP: usize = 256;

/// Matches the API side: short enough that a healthy Redis is never noticed,
/// long enough that a busy one is not mistaken for a dead one.
const REVOCATION_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(250);
const REVOCATION_RETRIES: u8 = 1;
const REVOCATION_RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(50);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevocationState {
    Valid,
    Revoked,
    Unknown,
}

const PRESENCE_TTL_SECS: u64 = 60;
const ACTIVE_TTL_SECS: u64 = 60;
const AWAY_AFTER_IDLE_SECS: i64 = 8 * 60;
const LAST_ACTIVE_TTL_SECS: i64 = 7 * 24 * 3600;
const PRESENCE_STATUS_TTL_SECS: i64 = 24 * 3600;

/// Distinct from the revocation code so the client can tell "you are too slow"
/// from "you may not connect" and reconnect immediately in the first case.
pub const BACKPRESSURE_CLOSE_CODE: u16 = 4003;

pub const HUDDLE_TTL_SECS: i64 = 120;

pub const HUDDLE_LEAVE_GRACE: std::time::Duration = std::time::Duration::from_secs(15);
pub const HELD_LEAVE_SWEEP: std::time::Duration = std::time::Duration::from_secs(1);
pub const HELD_LEAVE_STARTUP_WAIT: std::time::Duration = std::time::Duration::from_secs(35);
const HELD_LEAVES_KEY: &str = "huddles:leaving";
const HELD_LEAVE_BATCH: usize = 100;

pub const HUDDLE_SOCKET_TTL: std::time::Duration = std::time::Duration::from_secs(90);
pub const HUDDLE_REPLACED_TTL: std::time::Duration = std::time::Duration::from_secs(5 * 60);

const HUDDLE_SOCKETS_LUA: &str = r"
local function now_ms()
    local time = redis.call('TIME')
    return time[1] * 1000 + math.floor(time[2] / 1000)
end
local function holds_a_socket(sockets, user)
    redis.call('ZREMRANGEBYSCORE', sockets, '-inf', now_ms())
    local prefix = user .. ':'
    for _, socket in ipairs(redis.call('ZRANGE', sockets, 0, -1)) do
        if string.sub(socket, 1, string.len(prefix)) == prefix then
            return true
        end
    end
    return false
end
local function was_replaced(replaced, socket)
    return redis.call('ZSCORE', replaced, socket) ~= false
end
local function counts_here(replaced, first)
    for i = first, #ARGV do
        if not was_replaced(replaced, ARGV[i]) then
            return true
        end
    end
    return false
end
local function replace_socket(sockets, replaced, socket, kept_ms)
    local now = now_ms()
    redis.call('ZREM', sockets, socket)
    redis.call('ZREMRANGEBYSCORE', replaced, '-inf', now)
    redis.call('ZADD', replaced, now + kept_ms, socket)
    redis.call('PEXPIRE', replaced, kept_ms)
end
";

fn huddle_script(body: &str) -> redis::Script {
    redis::Script::new(&format!("{HUDDLE_SOCKETS_LUA}{body}"))
}

pub const DEFAULT_HUDDLE_LIMIT: usize = 100;

pub const DRAW_PER_SEC: f32 = 30.0;
pub const DRAW_BURST: f32 = 30.0;
pub const DRAW_MAX_POINTS: usize = 64;
const SCREEN_DRAWING_ON: &str = "on";
const SCREEN_DRAWING_OFF: &str = "off";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HuddleJoin {
    Full { limit: usize },
    Joined,
    Resumed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HuddleHold {
    Held,
    StillIn,
    Refused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HuddleLeave {
    StillIn,
    Left { was_held: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HuddleSocket {
    pub huddle_id: Uuid,
    pub user_id: Uuid,
    pub conn_id: Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldLeave {
    pub huddle_id: Uuid,
    pub user_id: Uuid,
    pub held_for: std::time::Duration,
    hold: String,
    entry: String,
}

impl HeldLeave {
    fn from_entry(entry: &str, closed_at_ms: i64) -> Option<Self> {
        let mut parts = entry.splitn(3, ':');
        let huddle_id = parts.next()?.parse().ok()?;
        let user_id = parts.next()?.parse().ok()?;
        let hold = parts.next()?.to_string();
        let held_ms = chrono::Utc::now().timestamp_millis() - closed_at_ms;
        Some(Self {
            huddle_id,
            user_id,
            held_for: std::time::Duration::from_millis(held_ms.max(0) as u64),
            hold,
            entry: entry.to_string(),
        })
    }
}

pub const SESSION_REVOKED_CLOSE_CODE: u16 = 4001;

/// Mirrors the API's `RevocationRecord`: a revocation invalidates every token
/// issued before it, minus one optionally spared session.
#[derive(Debug, serde::Deserialize)]
pub struct RevocationRecord {
    pub at: i64,
    #[serde(default)]
    pub except_jti: Option<Uuid>,
}

impl RevocationRecord {
    pub fn covers(&self, claims: &crate::Claims) -> bool {
        if claims.iat > self.at {
            return false;
        }
        !matches!((self.except_jti, claims.jti), (Some(except), Some(jti)) if except == jti)
    }
}

pub type WsSender = mpsc::Sender<Message>;

#[derive(Debug)]
pub struct Connection {
    pub user_id: Uuid,
    pub token_jti: Option<Uuid>,
    pub sender: WsSender,
    drop_signal: Option<oneshot::Sender<()>>,
    pub subscribed_workspaces: HashSet<Uuid>,
    pub subscribed_channels: HashSet<Uuid>,
    pub subscribed_huddles: HashSet<Uuid>,
    pub huddle_threads: HashMap<Uuid, HuddleThread>,
}

impl Connection {
    fn is_dropped(&self) -> bool {
        self.drop_signal.is_none()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HuddleThread {
    pub channel_id: Uuid,
    pub root_id: Uuid,
}

/// Who a delivery is for. `Everyone` is the live path; `Connection` is a replay
/// being handed to the one client that asked for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Audience {
    Everyone,
    Connection(Uuid),
}

impl Audience {
    fn includes(self, conn_id: &Uuid) -> bool {
        match self {
            Self::Everyone => true,
            Self::Connection(only) => only == *conn_id,
        }
    }
}

pub struct ConnectionManager {
    connections: DashMap<Uuid, Connection>,
    user_connections: DashMap<Uuid, HashSet<Uuid>>,
    db: PgPool,
    redis: redis::aio::ConnectionManager,
    huddle_limit: usize,
    huddle_leave_grace: std::time::Duration,
    held_leaves_key: String,
    huddle_socket_ttl: std::time::Duration,
    closing: AtomicBool,
    draw_budget: DashMap<Uuid, (f32, std::time::Instant)>,
}

impl std::fmt::Debug for ConnectionManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConnectionManager")
            .field("connections", &self.connections.len())
            .field("user_connections", &self.user_connections.len())
            .finish()
    }
}

impl ConnectionManager {
    pub fn new(db: PgPool, redis: redis::aio::ConnectionManager) -> Self {
        Self {
            connections: DashMap::new(),
            user_connections: DashMap::new(),
            db,
            redis,
            huddle_limit: DEFAULT_HUDDLE_LIMIT,
            huddle_leave_grace: HUDDLE_LEAVE_GRACE,
            held_leaves_key: HELD_LEAVES_KEY.to_string(),
            huddle_socket_ttl: HUDDLE_SOCKET_TTL,
            closing: AtomicBool::new(false),
            draw_budget: DashMap::new(),
        }
    }

    pub fn with_huddle_limit(mut self, limit: usize) -> Self {
        self.huddle_limit = limit;
        self
    }

    #[cfg(test)]
    pub fn holding_leaves(mut self, grace: std::time::Duration, key: &str) -> Self {
        self.huddle_leave_grace = grace;
        self.held_leaves_key = key.to_string();
        self
    }

    #[cfg(test)]
    pub fn forgetting_sockets_after(mut self, ttl: std::time::Duration) -> Self {
        self.huddle_socket_ttl = ttl;
        self
    }

    pub fn db(&self) -> &PgPool {
        &self.db
    }

    pub fn redis(&self) -> redis::aio::ConnectionManager {
        self.redis.clone()
    }

    /// Which of these channels the user actually belongs to, in one query. A
    /// client joins every channel it can see the moment it connects, and asking
    /// once per channel is a round trip per channel on every reconnect.
    pub async fn channel_memberships(&self, channel_ids: &[Uuid], user_id: Uuid) -> Vec<Uuid> {
        let result = sqlx::query_scalar!(
            "SELECT channel_id FROM channel_members WHERE channel_id = ANY($1) AND user_id = $2",
            channel_ids,
            user_id
        )
        .fetch_all(&self.db)
        .await;

        match result {
            Ok(ids) => ids,
            Err(e) => {
                warn!("channel_memberships DB error (denying) user={user_id}: {e}");
                Vec::new()
            }
        }
    }

    pub async fn huddle_seat(&self, huddle_id: Uuid, user_id: Uuid) -> Option<HuddleSeat> {
        match shared_common::huddle_access::huddle_seat(&self.db, huddle_id, user_id).await {
            Ok(seat) => seat,
            Err(e) => {
                warn!(
                    "huddle_seat DB error (denying) huddle={} user={}: {}",
                    huddle_id, user_id, e
                );
                None
            }
        }
    }

    pub async fn huddle_invitees(&self, huddle_id: Uuid) -> Vec<Uuid> {
        let result = sqlx::query_scalar!(
            "SELECT user_id FROM huddle_invites WHERE huddle_id = $1",
            huddle_id
        )
        .fetch_all(&self.db)
        .await;
        match result {
            Ok(ids) => ids,
            Err(e) => {
                warn!("huddle_invitees DB error huddle={}: {}", huddle_id, e);
                Vec::new()
            }
        }
    }

    pub async fn is_workspace_member(&self, workspace_id: Uuid, user_id: Uuid) -> bool {
        let result = sqlx::query_scalar!(
            r#"SELECT EXISTS(SELECT 1 FROM workspace_members WHERE workspace_id = $1 AND user_id = $2) AS "exists!""#,
            workspace_id,
            user_id
        )
        .fetch_one(&self.db)
        .await;

        match result {
            Ok(is_member) => is_member,
            Err(e) => {
                warn!(
                    "is_workspace_member DB error (denying) workspace={} user={}: {}",
                    workspace_id, user_id, e
                );
                false
            }
        }
    }

    pub fn add_connection(
        &self,
        conn_id: Uuid,
        user_id: Uuid,
        token_jti: Option<Uuid>,
        sender: WsSender,
    ) -> oneshot::Receiver<()> {
        let (drop_signal, dropped) = oneshot::channel();
        self.connections.insert(
            conn_id,
            Connection {
                user_id,
                token_jti,
                sender,
                drop_signal: Some(drop_signal),
                subscribed_workspaces: HashSet::new(),
                subscribed_channels: HashSet::new(),
                subscribed_huddles: HashSet::new(),
                huddle_threads: HashMap::new(),
            },
        );
        self.user_connections
            .entry(user_id)
            .or_default()
            .insert(conn_id);
        dropped
    }

    pub fn remove_connection(&self, conn_id: &Uuid) -> Option<(Uuid, bool)> {
        if let Some((_, conn)) = self.connections.remove(conn_id) {
            let mut was_last = false;
            if let Some(mut conns) = self.user_connections.get_mut(&conn.user_id) {
                conns.remove(conn_id);
                if conns.is_empty() {
                    drop(conns);
                    self.user_connections.remove(&conn.user_id);
                    self.draw_budget.remove(&conn.user_id);
                    was_last = true;
                }
            }
            Some((conn.user_id, was_last))
        } else {
            None
        }
    }

    pub fn subscribe_workspace(&self, conn_id: &Uuid, workspace_id: Uuid) {
        if let Some(mut conn) = self.connections.get_mut(conn_id) {
            conn.subscribed_workspaces.insert(workspace_id);
        }
    }

    pub fn join_channel(&self, conn_id: &Uuid, channel_id: Uuid) {
        if let Some(mut conn) = self.connections.get_mut(conn_id) {
            conn.subscribed_channels.insert(channel_id);
        }
    }

    /// Membership was proven when the connection joined the channel and is
    /// withdrawn the moment it is removed, so the subscription set is the
    /// answer — no round trip per keystroke.
    pub fn is_subscribed_to_channel(&self, conn_id: &Uuid, channel_id: Uuid) -> bool {
        self.connections
            .get(conn_id)
            .is_some_and(|conn| conn.subscribed_channels.contains(&channel_id))
    }

    pub fn leave_channel(&self, conn_id: &Uuid, channel_id: Uuid) {
        if let Some(mut conn) = self.connections.get_mut(conn_id) {
            conn.subscribed_channels.remove(&channel_id);
        }
    }

    pub fn join_huddle(&self, conn_id: &Uuid, huddle_id: Uuid) {
        if let Some(mut conn) = self.connections.get_mut(conn_id) {
            conn.subscribed_huddles.insert(huddle_id);
        }
    }

    /// Membership is checked when a connection subscribes, so a socket that is
    /// already subscribed keeps receiving until it closes. Removal has to reach
    /// in and drop the subscription.
    pub fn leave_channel_for_user(&self, user_id: Uuid, channel_id: Uuid) {
        let conn_ids: Vec<Uuid> = match self.user_connections.get(&user_id) {
            Some(conns) => conns.iter().copied().collect(),
            None => return,
        };
        for conn_id in conn_ids {
            if let Some(mut conn) = self.connections.get_mut(&conn_id) {
                conn.subscribed_channels.remove(&channel_id);
            }
        }
    }

    pub fn leave_workspace_for_user(&self, user_id: Uuid, workspace_id: Uuid) {
        let conn_ids: Vec<Uuid> = match self.user_connections.get(&user_id) {
            Some(conns) => conns.iter().copied().collect(),
            None => return,
        };
        for conn_id in conn_ids {
            if let Some(mut conn) = self.connections.get_mut(&conn_id) {
                conn.subscribed_workspaces.remove(&workspace_id);
            }
        }
    }

    pub fn leave_huddle(&self, conn_id: &Uuid, huddle_id: Uuid) -> bool {
        let Some(mut conn) = self.connections.get_mut(conn_id) else {
            return false;
        };
        conn.huddle_threads.remove(&huddle_id);
        conn.subscribed_huddles.remove(&huddle_id)
    }

    pub fn hear_huddle_thread(&self, conn_id: &Uuid, huddle_id: Uuid, thread: HuddleThread) {
        if let Some(mut conn) = self.connections.get_mut(conn_id) {
            if conn.subscribed_huddles.contains(&huddle_id) {
                conn.huddle_threads.insert(huddle_id, thread);
            }
        }
    }

    pub async fn huddle_thread(&self, huddle_id: Uuid) -> Option<HuddleThread> {
        match sqlx::query_as!(
            HuddleThread,
            r#"SELECT m.channel_id, m.id AS root_id
                 FROM huddle_sessions h
                 JOIN messages m ON m.id = h.message_id
                WHERE h.id = $1"#,
            huddle_id
        )
        .fetch_optional(&self.db)
        .await
        {
            Ok(thread) => thread,
            Err(e) => {
                warn!("huddle_thread DB error huddle={}: {}", huddle_id, e);
                None
            }
        }
    }

    pub fn huddle_ids_for_conn(&self, conn_id: &Uuid) -> Vec<Uuid> {
        self.connections
            .get(conn_id)
            .map(|c| c.subscribed_huddles.iter().copied().collect())
            .unwrap_or_default()
    }

    pub fn huddle_sockets_local(&self, user_id: Uuid, huddle_id: Uuid) -> Vec<Uuid> {
        let conn_ids: Vec<Uuid> = match self.user_connections.get(&user_id) {
            Some(conns) => conns.iter().copied().collect(),
            None => return Vec::new(),
        };
        conn_ids
            .into_iter()
            .filter(|conn_id| {
                self.connections
                    .get(conn_id)
                    .is_some_and(|conn| conn.subscribed_huddles.contains(&huddle_id))
            })
            .collect()
    }

    pub fn is_closing(&self) -> bool {
        self.closing.load(Ordering::SeqCst)
    }

    pub fn stop_admitting_to_huddles(&self) -> Vec<HuddleSocket> {
        self.closing.store(true, Ordering::SeqCst);
        let mut sockets = Vec::new();
        for mut conn in self.connections.iter_mut() {
            let conn_id = *conn.key();
            let user_id = conn.user_id;
            conn.huddle_threads.clear();
            sockets.extend(
                conn.subscribed_huddles
                    .drain()
                    .map(|huddle_id| HuddleSocket {
                        huddle_id,
                        user_id,
                        conn_id,
                    }),
            );
        }
        sockets
    }

    fn enqueue(&self, conn_id: &Uuid, message: &str) -> Option<Uuid> {
        let conn = self.connections.get(conn_id)?;
        if conn.is_dropped() {
            return None;
        }
        match conn
            .sender
            .try_send(Message::Text(message.to_string().into()))
        {
            Ok(()) => None,
            Err(mpsc::error::TrySendError::Full(_)) => {
                warn!(
                    "backpressure: writer channel full, dropping slow connection conn={} user={}",
                    conn_id, conn.user_id
                );
                metrics::counter!("realtime_backpressure_drops_total").increment(1);
                // Tell it why. Dropped silently, the client waits up to a
                // heartbeat to notice and then refetches everything; told to go
                // away, it reconnects at once and replays from its last id.
                let _ = conn.sender.try_send(Message::Close(Some(CloseFrame {
                    code: BACKPRESSURE_CLOSE_CODE,
                    reason: "too far behind".into(),
                })));
                Some(conn.user_id)
            }
            Err(mpsc::error::TrySendError::Closed(_)) => Some(conn.user_id),
        }
    }

    fn fan_out<F>(&self, message: &str, predicate: F)
    where
        F: Fn(&Connection) -> bool,
    {
        self.fan_out_to(Audience::Everyone, message, predicate);
    }

    /// Replay reuses this, restricted to one connection, so a replayed event
    /// goes through the *same* visibility predicate as the live one. Giving
    /// replay its own routing is where a naive implementation leaks a private
    /// channel into somebody's backlog.
    fn fan_out_to<F>(&self, audience: Audience, message: &str, predicate: F)
    where
        F: Fn(&Connection) -> bool,
    {
        let targets: Vec<Uuid> = self
            .connections
            .iter()
            .filter(|c| audience.includes(c.key()) && predicate(c.value()))
            .map(|c| *c.key())
            .collect();

        for conn_id in targets {
            if let Some(user_id) = self.enqueue(&conn_id, message) {
                self.drop_dead_connection(&conn_id, user_id);
            }
        }
    }

    fn drop_dead_connection(&self, conn_id: &Uuid, _user_id: Uuid) {
        let Some(mut conn) = self.connections.get_mut(conn_id) else {
            return;
        };
        if let Some(signal) = conn.drop_signal.take() {
            let _ = signal.send(());
        }
    }

    pub async fn broadcast_to_channel(&self, audience: Audience, channel_id: Uuid, message: &str) {
        self.fan_out_to(audience, message, |c| {
            c.subscribed_channels.contains(&channel_id)
        });
    }

    pub async fn broadcast_to_channel_or_thread(
        &self,
        audience: Audience,
        channel_id: Uuid,
        thread_ids: &[Uuid],
        message: &str,
    ) {
        self.fan_out_to(audience, message, |c| {
            c.subscribed_channels.contains(&channel_id)
                || c.huddle_threads.values().any(|thread| {
                    thread.channel_id == channel_id && thread_ids.contains(&thread.root_id)
                })
        });
    }

    pub async fn broadcast_to_workspace(
        &self,
        audience: Audience,
        workspace_id: Uuid,
        message: &str,
    ) {
        self.fan_out_to(audience, message, |c| {
            c.subscribed_workspaces.contains(&workspace_id)
        });
    }

    pub async fn broadcast_to_huddle(&self, audience: Audience, huddle_id: Uuid, message: &str) {
        self.fan_out_to(audience, message, |c| {
            c.subscribed_huddles.contains(&huddle_id)
        });
    }

    pub async fn broadcast_to_all(&self, audience: Audience, message: &str) {
        self.fan_out_to(audience, message, |_| true);
    }

    pub async fn send_to_user(&self, audience: Audience, user_id: Uuid, message: &str) {
        let conn_ids: Vec<Uuid> = match self.user_connections.get(&user_id) {
            Some(conns) => conns.iter().copied().collect(),
            None => return,
        };
        for conn_id in conn_ids.into_iter().filter(|id| audience.includes(id)) {
            if let Some(uid) = self.enqueue(&conn_id, message) {
                self.drop_dead_connection(&conn_id, uid);
            }
        }
    }

    /// One frame to one socket, without going through a visibility predicate:
    /// used for answers to that client's own request, never for fan-out.
    pub fn send_to_conn(&self, conn_id: Uuid, message: &str) {
        if let Some(user_id) = self.enqueue(&conn_id, message) {
            self.drop_dead_connection(&conn_id, user_id);
        }
    }

    pub fn connection_count(&self) -> usize {
        self.connections.len()
    }

    pub fn disconnect_user(&self, user_id: Uuid, reason: &str) {
        self.disconnect_user_except(user_id, None, reason);
    }

    /// A revoked session must not linger until its token deadline. The close
    /// frame carries a code the client uses to stop reconnecting instead of
    /// looping against a socket it can no longer open.
    pub fn disconnect_user_except(&self, user_id: Uuid, except_jti: Option<Uuid>, reason: &str) {
        let conn_ids: Vec<Uuid> = match self.user_connections.get(&user_id) {
            Some(conns) => conns.iter().copied().collect(),
            None => return,
        };
        for conn_id in conn_ids {
            if let Some(conn) = self.connections.get(&conn_id) {
                if except_jti.is_some() && conn.token_jti == except_jti {
                    continue;
                }
                let frame = CloseFrame {
                    code: SESSION_REVOKED_CLOSE_CODE,
                    reason: reason.to_string().into(),
                };
                let _ = conn.sender.try_send(Message::Close(Some(frame)));
            }
        }
    }

    /// Same three answers as the API's `revocation_state`, for the same reason:
    /// a store that cannot be reached is not a session that is fine. Here it
    /// matters more, because the thing being granted is a socket that stays open
    /// and keeps receiving messages rather than one request.
    pub async fn revocation_state(&self, claims: &crate::Claims) -> RevocationState {
        let mut last_error = None;

        for attempt in 0..=REVOCATION_RETRIES {
            let mut conn = self.redis.clone();
            let read = conn.get::<_, Option<String>>(format!("revoked:{}", claims.sub));

            match tokio::time::timeout(REVOCATION_TIMEOUT, read).await {
                Ok(Ok(Some(payload))) => {
                    return match serde_json::from_str::<RevocationRecord>(&payload) {
                        Ok(record) if record.covers(claims) => RevocationState::Revoked,
                        Ok(_) => RevocationState::Valid,
                        Err(_) => RevocationState::Revoked,
                    };
                }
                Ok(Ok(None)) => return RevocationState::Valid,
                Ok(Err(e)) => last_error = Some(e.to_string()),
                Err(_) => last_error = Some("timed out".to_string()),
            }

            if attempt < REVOCATION_RETRIES {
                tokio::time::sleep(REVOCATION_RETRY_DELAY).await;
            }
        }

        metrics::counter!("auth_revocation_lookup_failures_total").increment(1);
        warn!(
            "revocation lookup failed for user {}, refusing the socket: {}",
            claims.sub,
            last_error.unwrap_or_default()
        );
        RevocationState::Unknown
    }

    fn presence_key(workspace_id: &Uuid) -> String {
        format!("presence:ws:{workspace_id}")
    }

    fn now_secs() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    }

    /// One sorted set per workspace, scored by the moment the entry goes stale.
    /// Reading presence used to mean scanning the whole Redis keyspace — which
    /// also holds rate-limit keys, revocation flags and huddle membership, so the
    /// cost grew with traffic that has nothing to do with presence, on a path
    /// that runs for every `subscribe` frame.
    ///
    /// A node that dies leaves entries behind; they expire by score and are
    /// trimmed on the next read, so there is no sweeper to run and nothing stays
    /// online forever.
    pub async fn presence_set_online(&self, user_id: Uuid, workspace_ids: &[Uuid]) {
        if workspace_ids.is_empty() {
            return;
        }
        let mut conn = self.redis.clone();
        let expires_at = Self::now_secs() + PRESENCE_TTL_SECS as i64;

        let mut pipe = redis::pipe();
        for workspace_id in workspace_ids {
            pipe.zadd(
                Self::presence_key(workspace_id),
                user_id.to_string(),
                expires_at,
            )
            .ignore();
        }
        if let Err(e) = pipe.query_async::<()>(&mut conn).await {
            warn!("presence_set_online redis error user={}: {}", user_id, e);
        }
    }

    pub async fn activity_set(&self, user_id: Uuid, conn_id: Uuid, active: bool) {
        let mut conn = self.redis.clone();
        let key = format!("active:user:{user_id}");
        let now = Self::now_secs();
        let mut pipe = redis::pipe();
        if active {
            pipe.hset(&key, conn_id.to_string(), now + ACTIVE_TTL_SECS as i64)
                .ignore()
                .expire(&key, ACTIVE_TTL_SECS as i64)
                .ignore()
                .set_ex(
                    Self::last_active_key(user_id),
                    now,
                    LAST_ACTIVE_TTL_SECS as u64,
                )
                .ignore();
        } else {
            pipe.hdel(&key, conn_id.to_string()).ignore();
        }
        if let Err(e) = pipe.query_async::<()>(&mut conn).await {
            warn!("activity_set redis error user={}: {}", user_id, e);
        }
    }

    fn last_active_key(user_id: Uuid) -> String {
        format!("last_active:user:{user_id}")
    }

    fn presence_status_key(user_id: Uuid) -> String {
        format!("presence:status:{user_id}")
    }

    pub async fn presence_arrived(&self, user_id: Uuid) {
        let mut conn = self.redis.clone();
        let res: redis::RedisResult<()> = redis::cmd("SET")
            .arg(Self::last_active_key(user_id))
            .arg(Self::now_secs())
            .arg("NX")
            .arg("EX")
            .arg(LAST_ACTIVE_TTL_SECS)
            .query_async(&mut conn)
            .await;
        if let Err(e) = res {
            warn!("presence_arrived redis error user={}: {}", user_id, e);
        }
    }

    pub async fn presence_of_connected(&self, user_ids: &[Uuid]) -> Vec<(Uuid, Presence)> {
        if user_ids.is_empty() {
            return Vec::new();
        }
        let away_on_purpose: HashSet<Uuid> = match sqlx::query_scalar!(
            "SELECT id FROM users WHERE id = ANY($1) AND (manual_away OR calendar_away_until > NOW())",
            user_ids
        )
        .fetch_all(&self.db)
        .await
        {
            Ok(ids) => ids.into_iter().collect(),
            Err(e) => {
                warn!("manual away lookup failed: {}", e);
                HashSet::new()
            }
        };

        let mut conn = self.redis.clone();
        let keys: Vec<String> = user_ids
            .iter()
            .map(|id| Self::last_active_key(*id))
            .collect();
        let last_active: Vec<Option<i64>> =
            match redis::cmd("MGET").arg(&keys).query_async(&mut conn).await {
                Ok(values) => values,
                Err(e) => {
                    warn!("last activity lookup failed: {}", e);
                    vec![None; user_ids.len()]
                }
            };

        let idle_before = Self::now_secs() - AWAY_AFTER_IDLE_SECS;
        user_ids
            .iter()
            .zip(last_active)
            .map(|(id, last)| {
                let idle = last.is_none_or(|at| at <= idle_before);
                let presence = if away_on_purpose.contains(id) || idle {
                    Presence::Away
                } else {
                    Presence::Online
                };
                (*id, presence)
            })
            .collect()
    }

    pub async fn presence_sync(&self, user_id: Uuid) {
        let presence = self
            .presence_of_connected(&[user_id])
            .await
            .first()
            .map_or(Presence::Online, |(_, presence)| *presence);
        let _ = self.presence_settle(user_id, presence).await;
    }

    pub async fn presence_settle(&self, user_id: Uuid, presence: Presence) -> bool {
        let mut conn = self.redis.clone();
        let previous: redis::RedisResult<Option<String>> = redis::cmd("SET")
            .arg(Self::presence_status_key(user_id))
            .arg(presence.as_str())
            .arg("GET")
            .arg("EX")
            .arg(PRESENCE_STATUS_TTL_SECS)
            .query_async(&mut conn)
            .await;
        let changed = match previous {
            Ok(previous) => previous.as_deref().and_then(Presence::parse) != Some(presence),
            Err(e) => {
                warn!("presence_settle redis error user={}: {}", user_id, e);
                true
            }
        };
        if changed {
            self.publish_presence(user_id, presence).await;
        }
        changed
    }

    pub fn has_local_connection(&self, user_id: Uuid) -> bool {
        self.user_connections
            .get(&user_id)
            .is_some_and(|conns| !conns.is_empty())
    }

    pub async fn presence_refresh(&self, user_id: Uuid, workspace_ids: &[Uuid]) {
        self.presence_set_online(user_id, workspace_ids).await;
    }

    /// Returns whether the user is now offline everywhere. With a sorted set the
    /// last writer wins and the score is the latest heartbeat, so a user with a
    /// live connection on another node keeps a future score and stays online —
    /// which is the behaviour the per-node keys were approximating.
    pub async fn presence_clear(&self, user_id: Uuid, workspace_ids: &[Uuid]) -> bool {
        if workspace_ids.is_empty() {
            return true;
        }
        let mut conn = self.redis.clone();
        let mut pipe = redis::pipe();
        for workspace_id in workspace_ids {
            pipe.zrem(Self::presence_key(workspace_id), user_id.to_string())
                .ignore();
        }
        if let Err(e) = pipe.query_async::<()>(&mut conn).await {
            warn!("presence_clear redis error user={}: {}", user_id, e);
            return false;
        }
        true
    }

    pub async fn online_users_in_workspace(&self, workspace_id: Uuid) -> Vec<Uuid> {
        let started = std::time::Instant::now();
        let mut conn = self.redis.clone();
        let key = Self::presence_key(&workspace_id);
        let now = Self::now_secs();

        let mut pipe = redis::pipe();
        pipe.cmd("ZREMRANGEBYSCORE")
            .arg(&key)
            .arg("-inf")
            .arg(now)
            .ignore();
        pipe.cmd("ZRANGEBYSCORE").arg(&key).arg(now).arg("+inf");

        let result: redis::RedisResult<(Vec<String>,)> = pipe.query_async(&mut conn).await;
        let users = match result {
            Ok((raw,)) => raw
                .into_iter()
                .filter_map(|id| id.parse::<Uuid>().ok())
                .collect(),
            Err(e) => {
                warn!(
                    "online_users_in_workspace redis error workspace={}: {}",
                    workspace_id, e
                );
                Vec::new()
            }
        };

        metrics::histogram!("realtime_presence_query_duration_seconds")
            .record(started.elapsed().as_secs_f64());
        users
    }

    /// Losing membership should take the user out of that workspace's presence
    /// immediately rather than at the end of the TTL, when anyone still looking
    /// would see a ghost.
    pub async fn presence_leave_workspace(&self, user_id: Uuid, workspace_id: Uuid) {
        let mut conn = self.redis.clone();
        let res: redis::RedisResult<()> = conn
            .zrem(Self::presence_key(&workspace_id), user_id.to_string())
            .await;
        if let Err(e) = res {
            warn!(
                "presence_leave_workspace redis error user={} workspace={}: {}",
                user_id, workspace_id, e
            );
        }
    }

    pub async fn user_workspace_ids(&self, user_id: Uuid) -> Vec<Uuid> {
        let result = sqlx::query_scalar!(
            "SELECT workspace_id FROM workspace_members WHERE user_id = $1",
            user_id
        )
        .fetch_all(&self.db)
        .await;
        match result {
            Ok(ids) => ids,
            Err(e) => {
                warn!("user_workspace_ids DB error user={}: {}", user_id, e);
                Vec::new()
            }
        }
    }

    pub fn send_to_workspace_members(&self, workspace_ids: &[Uuid], message: &str) {
        self.fan_out(message, |c| {
            c.subscribed_workspaces
                .iter()
                .any(|w| workspace_ids.contains(w))
        });
    }

    pub async fn publish_presence(&self, user_id: Uuid, status: Presence) {
        let workspace_ids = self.user_workspace_ids(user_id).await;
        self.publish_event(
            "events:presence",
            "presence.changed",
            serde_json::json!({
                "user_id": user_id,
                "status": status,
                "workspace_ids": workspace_ids,
            }),
        )
        .await;
    }

    pub async fn publish_typing(&self, channel_id: Uuid, user_id: Uuid, is_typing: bool) {
        self.publish_event(
            "events:typing",
            "typing.indicator",
            serde_json::json!({
                "channel_id": channel_id,
                "user_id": user_id,
                "is_typing": is_typing,
            }),
        )
        .await;
    }

    fn huddle_channel(event_type: &str) -> &'static str {
        match event_type {
            "huddle.member_joined" | "huddle.member_left" => "events:huddle",
            _ => "events:huddle-signal",
        }
    }

    pub async fn publish_huddle(&self, event_type: &str, payload: serde_json::Value) {
        self.publish_huddle_that_happened(event_type, payload, std::time::Duration::ZERO)
            .await;
    }

    pub async fn publish_huddle_that_happened(
        &self,
        event_type: &str,
        payload: serde_json::Value,
        ago: std::time::Duration,
    ) {
        let channel = Self::huddle_channel(event_type);
        if channel == "events:huddle" {
            if let Some(workspace_id) = self.huddle_workspace_id(&payload).await {
                self.log_membership(workspace_id, event_type, &payload, ago)
                    .await;
            }
        }
        self.publish_event(channel, event_type, payload).await;
    }

    pub async fn announce_huddle(&self, event_type: &str, payload: serde_json::Value) {
        self.publish_event(Self::huddle_channel(event_type), event_type, payload)
            .await;
    }

    async fn log_membership(
        &self,
        workspace_id: Uuid,
        event_type: &str,
        payload: &serde_json::Value,
        ago: std::time::Duration,
    ) {
        let mut event = shared_events::Event::new(event_type, payload.clone());
        let staged = sqlx::query!(
            "INSERT INTO event_outbox
                    (event_id, event_type, workspace_id, payload, created_at, claimed_at)
             VALUES ($1, $2, $3, $4, NOW() - make_interval(secs => $5),
                     CASE WHEN $5::float8 > 0 THEN NOW() END)
             RETURNING id, created_at",
            event.id,
            event_type,
            workspace_id,
            payload,
            ago.as_secs_f64()
        )
        .fetch_one(&self.db)
        .await;
        let row_id = match staged {
            Ok(row) => {
                event.timestamp = row.created_at;
                Some(row.id)
            }
            Err(e) => {
                warn!(
                    "{} (id={}) is not in the outbox, the stream is its only copy: {}",
                    event_type, event.id, e
                );
                None
            }
        };

        if !self.append_to_stream(workspace_id, &event).await {
            return;
        }
        let Some(row_id) = row_id else {
            return;
        };
        let marked = sqlx::query!(
            "UPDATE event_outbox SET published_at = NOW() WHERE id = $1",
            row_id
        )
        .execute(&self.db)
        .await;
        if let Err(e) = marked {
            warn!("could not mark outbox row {} as published: {}", row_id, e);
        }
    }

    async fn huddle_workspace_id(&self, payload: &serde_json::Value) -> Option<Uuid> {
        let huddle_id: Uuid = payload.get("huddle_id")?.as_str()?.parse().ok()?;
        let result = sqlx::query_scalar!(
            "SELECT workspace_id FROM huddle_sessions WHERE id = $1",
            huddle_id
        )
        .fetch_optional(&self.db)
        .await;
        match result {
            Ok(id) => id,
            Err(e) => {
                warn!("huddle_workspace_id DB error huddle={}: {}", huddle_id, e);
                None
            }
        }
    }

    async fn append_to_stream(&self, workspace_id: Uuid, event: &shared_events::Event) -> bool {
        let Ok(body) = serde_json::to_string(event) else {
            return false;
        };
        let key = shared_events::workspace_stream(workspace_id);
        let mut conn = self.redis.clone();
        let _: redis::RedisResult<()> = redis::cmd("SADD")
            .arg(shared_events::STREAM_INDEX_KEY)
            .arg(&key)
            .query_async(&mut conn)
            .await;
        let appended: redis::RedisResult<String> = redis::cmd("XADD")
            .arg(&key)
            .arg("MAXLEN")
            .arg("~")
            .arg(shared_events::STREAM_MAXLEN)
            .arg("*")
            .arg("event")
            .arg(&body)
            .query_async(&mut conn)
            .await;
        match appended {
            Ok(_) => true,
            Err(e) => {
                warn!(
                    "XADD to {} failed for {} (id={}): {}",
                    key, event.event_type, event.id, e
                );
                false
            }
        }
    }

    fn huddle_members_key(huddle_id: &Uuid) -> String {
        format!("huddle:{huddle_id}:members")
    }

    fn huddle_screens_key(huddle_id: &Uuid) -> String {
        format!("huddle:{huddle_id}:screens")
    }

    fn huddle_leaving_key(huddle_id: &Uuid) -> String {
        format!("huddle:{huddle_id}:leaving")
    }

    fn huddle_sockets_key(huddle_id: &Uuid) -> String {
        format!("huddle:{huddle_id}:sockets")
    }

    fn huddle_replaced_key(huddle_id: &Uuid) -> String {
        format!("huddle:{huddle_id}:replaced")
    }

    fn huddle_socket(user_id: Uuid, conn_id: Uuid) -> String {
        format!("{user_id}:{conn_id}")
    }

    fn huddle_replaced_socket(user_id: Uuid, replaces: Option<Uuid>) -> String {
        replaces
            .map(|replaced| Self::huddle_socket(user_id, replaced))
            .unwrap_or_default()
    }

    fn huddle_sockets(user_id: Uuid, conn_ids: &[Uuid]) -> Vec<String> {
        conn_ids
            .iter()
            .map(|conn_id| Self::huddle_socket(user_id, *conn_id))
            .collect()
    }

    pub fn allow_draw(&self, user_id: Uuid) -> bool {
        let now = std::time::Instant::now();
        let mut budget = self.draw_budget.entry(user_id).or_insert((DRAW_BURST, now));
        let (tokens, last) = *budget;
        let tokens =
            (tokens + now.duration_since(last).as_secs_f32() * DRAW_PER_SEC).min(DRAW_BURST);
        if tokens < 1.0 {
            *budget = (tokens, now);
            return false;
        }
        *budget = (tokens - 1.0, now);
        true
    }

    pub async fn huddle_redis_screen(&self, huddle_id: Uuid, user_id: Uuid, sharing: bool) {
        let mut conn = self.redis.clone();
        let key = Self::huddle_screens_key(&huddle_id);
        let mut pipe = redis::pipe();
        if sharing {
            pipe.hset_nx(&key, user_id.to_string(), SCREEN_DRAWING_ON)
                .ignore()
                .expire(&key, HUDDLE_TTL_SECS)
                .ignore();
        } else {
            pipe.hdel(&key, user_id.to_string()).ignore();
        }
        let done: redis::RedisResult<()> = pipe.query_async(&mut conn).await;
        if let Err(e) = done {
            warn!("huddle_redis_screen redis error huddle={huddle_id}: {e}");
        }
    }

    pub async fn huddle_redis_set_drawing(
        &self,
        huddle_id: Uuid,
        user_id: Uuid,
        enabled: bool,
    ) -> bool {
        let script = redis::Script::new(
            r"
            if redis.call('HEXISTS', KEYS[1], ARGV[1]) == 0 then return 0 end
            redis.call('HSET', KEYS[1], ARGV[1], ARGV[2])
            return 1
            ",
        );
        let mut conn = self.redis.clone();
        let set: redis::RedisResult<i64> = script
            .key(Self::huddle_screens_key(&huddle_id))
            .arg(user_id.to_string())
            .arg(if enabled {
                SCREEN_DRAWING_ON
            } else {
                SCREEN_DRAWING_OFF
            })
            .invoke_async(&mut conn)
            .await;
        set.unwrap_or(0) == 1
    }

    pub async fn huddle_redis_may_draw(
        &self,
        huddle_id: Uuid,
        user_id: Uuid,
        sharer_id: Uuid,
    ) -> bool {
        let mut conn = self.redis.clone();
        let answer: redis::RedisResult<(bool, Option<String>)> = redis::pipe()
            .sismember(Self::huddle_members_key(&huddle_id), user_id.to_string())
            .hget(Self::huddle_screens_key(&huddle_id), sharer_id.to_string())
            .query_async(&mut conn)
            .await;
        matches!(answer, Ok((true, Some(state))) if state == SCREEN_DRAWING_ON)
    }

    #[cfg(test)]
    pub async fn huddle_redis_join(&self, huddle_id: Uuid, user_id: Uuid) {
        let mut conn = self.redis.clone();
        let key = Self::huddle_members_key(&huddle_id);
        let _: redis::RedisResult<()> = conn.sadd(&key, user_id.to_string()).await;
        let _: redis::RedisResult<()> = conn.expire(&key, HUDDLE_TTL_SECS).await;
        let _: redis::RedisResult<()> = conn
            .expire(Self::huddle_screens_key(&huddle_id), HUDDLE_TTL_SECS)
            .await;
    }

    pub async fn huddle_redis_try_join(
        &self,
        huddle_id: Uuid,
        user_id: Uuid,
        conn_id: Uuid,
        replaces: Option<Uuid>,
    ) -> HuddleJoin {
        let script = huddle_script(
            r"
            local limit = tonumber(ARGV[2])
            if redis.call('SISMEMBER', KEYS[1], ARGV[1]) == 0
                and redis.call('SCARD', KEYS[1]) >= limit then
                return -limit
            end
            local now = now_ms()
            redis.call('ZREM', KEYS[4], ARGV[4])
            if ARGV[6] ~= '' then
                replace_socket(KEYS[3], KEYS[4], ARGV[6], tonumber(ARGV[7]))
            end
            redis.call('SADD', KEYS[1], ARGV[1])
            redis.call('ZADD', KEYS[3], now + tonumber(ARGV[5]), ARGV[4])
            redis.call('EXPIRE', KEYS[1], tonumber(ARGV[3]))
            redis.call('EXPIRE', KEYS[3], tonumber(ARGV[3]))
            return 1 + redis.call('HDEL', KEYS[2], ARGV[1])
            ",
        );
        let leaving = Self::huddle_leaving_key(&huddle_id);
        let mut conn = self.redis.clone();
        let joined: redis::RedisResult<i64> = script
            .key(Self::huddle_members_key(&huddle_id))
            .key(&leaving)
            .key(Self::huddle_sockets_key(&huddle_id))
            .key(Self::huddle_replaced_key(&huddle_id))
            .arg(user_id.to_string())
            .arg(self.huddle_limit)
            .arg(HUDDLE_TTL_SECS)
            .arg(Self::huddle_socket(user_id, conn_id))
            .arg(self.huddle_socket_ttl.as_millis() as u64)
            .arg(Self::huddle_replaced_socket(user_id, replaces))
            .arg(HUDDLE_REPLACED_TTL.as_millis() as u64)
            .invoke_async(&mut conn)
            .await;
        match joined {
            Ok(code) if code < 0 => HuddleJoin::Full {
                limit: code.unsigned_abs() as usize,
            },
            Ok(2) => HuddleJoin::Resumed,
            Ok(_) => HuddleJoin::Joined,
            Err(e) => {
                warn!("huddle_redis_try_join redis error huddle={huddle_id}: {e}");
                let _: redis::RedisResult<()> = conn.hdel(&leaving, user_id.to_string()).await;
                HuddleJoin::Joined
            }
        }
    }

    pub async fn huddle_redis_hold_leave(
        &self,
        huddle_id: Uuid,
        user_id: Uuid,
        conn_id: Uuid,
        others_here: &[Uuid],
    ) -> HuddleHold {
        let script = huddle_script(
            r"
            redis.call('ZREM', KEYS[1], ARGV[2])
            if counts_here(KEYS[4], 6) or holds_a_socket(KEYS[1], ARGV[1]) then return 0 end
            if was_replaced(KEYS[4], ARGV[2])
                and (redis.call('SISMEMBER', KEYS[5], ARGV[1]) == 0
                    or redis.call('HEXISTS', KEYS[2], ARGV[1]) == 1) then
                return 0
            end
            redis.call('HSET', KEYS[2], ARGV[1], ARGV[3])
            redis.call('ZADD', KEYS[3], ARGV[5], ARGV[4])
            return 1
            ",
        );
        let hold = Uuid::new_v4().to_string();
        let mut conn = self.redis.clone();
        let held: redis::RedisResult<i64> = script
            .key(Self::huddle_sockets_key(&huddle_id))
            .key(Self::huddle_leaving_key(&huddle_id))
            .key(&self.held_leaves_key)
            .key(Self::huddle_replaced_key(&huddle_id))
            .key(Self::huddle_members_key(&huddle_id))
            .arg(user_id.to_string())
            .arg(Self::huddle_socket(user_id, conn_id))
            .arg(&hold)
            .arg(format!("{huddle_id}:{user_id}:{hold}"))
            .arg(chrono::Utc::now().timestamp_millis())
            .arg(Self::huddle_sockets(user_id, others_here))
            .invoke_async(&mut conn)
            .await;
        match held {
            Ok(1) => HuddleHold::Held,
            Ok(_) => HuddleHold::StillIn,
            Err(e) => {
                warn!("huddle_redis_hold_leave redis error huddle={huddle_id}: {e}");
                HuddleHold::Refused
            }
        }
    }

    pub async fn huddle_redis_due_leaves(&self) -> Vec<HeldLeave> {
        let due_before =
            chrono::Utc::now().timestamp_millis() - self.huddle_leave_grace.as_millis() as i64;
        let mut conn = self.redis.clone();
        let entries: redis::RedisResult<Vec<(String, f64)>> = redis::cmd("ZRANGEBYSCORE")
            .arg(&self.held_leaves_key)
            .arg("-inf")
            .arg(due_before)
            .arg("WITHSCORES")
            .arg("LIMIT")
            .arg(0)
            .arg(HELD_LEAVE_BATCH)
            .query_async(&mut conn)
            .await;
        let entries = match entries {
            Ok(entries) => entries,
            Err(e) => {
                warn!("huddle_redis_due_leaves redis error: {e}");
                return Vec::new();
            }
        };
        let mut due = Vec::with_capacity(entries.len());
        for (entry, closed_at_ms) in entries {
            match HeldLeave::from_entry(&entry, closed_at_ms as i64) {
                Some(held) => due.push(held),
                None => {
                    let _: redis::RedisResult<()> = conn.zrem(&self.held_leaves_key, &entry).await;
                }
            }
        }
        due
    }

    pub async fn huddle_redis_end_hold(&self, held: &HeldLeave) -> bool {
        let script = huddle_script(
            r"
            redis.call('ZREM', KEYS[1], ARGV[1])
            if redis.call('HGET', KEYS[2], ARGV[2]) ~= ARGV[3] then return 0 end
            redis.call('HDEL', KEYS[2], ARGV[2])
            if counts_here(KEYS[6], 4) or holds_a_socket(KEYS[5], ARGV[2]) then return 0 end
            redis.call('SREM', KEYS[3], ARGV[2])
            redis.call('HDEL', KEYS[4], ARGV[2])
            return 1
            ",
        );
        let here = self.huddle_sockets_local(held.user_id, held.huddle_id);
        let mut conn = self.redis.clone();
        let ended: redis::RedisResult<i64> = script
            .key(&self.held_leaves_key)
            .key(Self::huddle_leaving_key(&held.huddle_id))
            .key(Self::huddle_members_key(&held.huddle_id))
            .key(Self::huddle_screens_key(&held.huddle_id))
            .key(Self::huddle_sockets_key(&held.huddle_id))
            .key(Self::huddle_replaced_key(&held.huddle_id))
            .arg(&held.entry)
            .arg(held.user_id.to_string())
            .arg(&held.hold)
            .arg(Self::huddle_sockets(held.user_id, &here))
            .invoke_async(&mut conn)
            .await;
        match ended {
            Ok(left) => left == 1,
            Err(e) => {
                warn!(
                    "huddle_redis_end_hold redis error huddle={}: {e}",
                    held.huddle_id
                );
                false
            }
        }
    }

    pub async fn huddle_redis_leave(
        &self,
        huddle_id: Uuid,
        user_id: Uuid,
        conn_id: Uuid,
        replaces: Option<Uuid>,
        others_here: &[Uuid],
    ) -> HuddleLeave {
        let script = huddle_script(
            r"
            redis.call('ZREM', KEYS[1], ARGV[2])
            if ARGV[3] ~= '' and redis.call('SISMEMBER', KEYS[2], ARGV[1]) == 1 then
                replace_socket(KEYS[1], KEYS[5], ARGV[3], tonumber(ARGV[4]))
            end
            if counts_here(KEYS[5], 5) or holds_a_socket(KEYS[1], ARGV[1]) then return -1 end
            if was_replaced(KEYS[5], ARGV[2])
                and redis.call('SISMEMBER', KEYS[2], ARGV[1]) == 0 then
                return -1
            end
            redis.call('HDEL', KEYS[3], ARGV[1])
            redis.call('HDEL', KEYS[4], ARGV[1])
            return redis.call('SREM', KEYS[2], ARGV[1])
            ",
        );
        let mut conn = self.redis.clone();
        let removed: redis::RedisResult<i64> = script
            .key(Self::huddle_sockets_key(&huddle_id))
            .key(Self::huddle_members_key(&huddle_id))
            .key(Self::huddle_screens_key(&huddle_id))
            .key(Self::huddle_leaving_key(&huddle_id))
            .key(Self::huddle_replaced_key(&huddle_id))
            .arg(user_id.to_string())
            .arg(Self::huddle_socket(user_id, conn_id))
            .arg(Self::huddle_replaced_socket(user_id, replaces))
            .arg(HUDDLE_REPLACED_TTL.as_millis() as u64)
            .arg(Self::huddle_sockets(user_id, others_here))
            .invoke_async(&mut conn)
            .await;
        match removed {
            Ok(removed) if removed < 0 => HuddleLeave::StillIn,
            Ok(removed) => HuddleLeave::Left {
                was_held: removed > 0,
            },
            Err(e) => {
                warn!("huddle_redis_leave redis error huddle={huddle_id}: {e}");
                if others_here.is_empty() {
                    HuddleLeave::Left { was_held: true }
                } else {
                    HuddleLeave::StillIn
                }
            }
        }
    }

    async fn huddle_redis_renew(&self, huddle_id: Uuid, user_id: Uuid, conn_id: Uuid) {
        let script = huddle_script(
            r"
            if was_replaced(KEYS[4], ARGV[2]) then return 0 end
            redis.call('SADD', KEYS[1], ARGV[1])
            redis.call('ZADD', KEYS[2], now_ms() + tonumber(ARGV[4]), ARGV[2])
            for key = 1, 3 do
                redis.call('EXPIRE', KEYS[key], tonumber(ARGV[3]))
            end
            return 1
            ",
        );
        let mut conn = self.redis.clone();
        let renewed: redis::RedisResult<i64> = script
            .key(Self::huddle_members_key(&huddle_id))
            .key(Self::huddle_sockets_key(&huddle_id))
            .key(Self::huddle_screens_key(&huddle_id))
            .key(Self::huddle_replaced_key(&huddle_id))
            .arg(user_id.to_string())
            .arg(Self::huddle_socket(user_id, conn_id))
            .arg(HUDDLE_TTL_SECS)
            .arg(self.huddle_socket_ttl.as_millis() as u64)
            .invoke_async(&mut conn)
            .await;
        if let Err(e) = renewed {
            warn!("huddle_redis_renew redis error huddle={huddle_id}: {e}");
        }
    }

    pub async fn huddle_redis_is_member(&self, huddle_id: Uuid, user_id: Uuid) -> bool {
        let mut conn = self.redis.clone();
        let key = Self::huddle_members_key(&huddle_id);
        let res: redis::RedisResult<bool> = conn.sismember(&key, user_id.to_string()).await;
        res.unwrap_or(false)
    }

    pub async fn huddle_redis_members(&self, huddle_id: Uuid) -> Vec<Uuid> {
        let mut conn = self.redis.clone();
        let key = Self::huddle_members_key(&huddle_id);
        let res: redis::RedisResult<Vec<String>> = conn.smembers(&key).await;
        match res {
            Ok(v) => v.into_iter().filter_map(|s| s.parse().ok()).collect(),
            Err(e) => {
                warn!(
                    "huddle_redis_members redis error huddle={}: {}",
                    huddle_id, e
                );
                Vec::new()
            }
        }
    }

    pub async fn huddle_redis_refresh_conn(&self, conn_id: &Uuid, user_id: Uuid) {
        for huddle_id in self.huddle_ids_for_conn(conn_id) {
            self.huddle_redis_renew(huddle_id, user_id, *conn_id).await;
        }
    }

    async fn publish_event(
        &self,
        redis_channel: &str,
        event_type: &str,
        payload: serde_json::Value,
    ) {
        let envelope = serde_json::json!({
            "event_type": event_type,
            "payload": payload,
        });
        let json = envelope.to_string();
        let mut conn = self.redis.clone();
        let res: redis::RedisResult<()> = conn.publish(redis_channel, json).await;
        if let Err(e) = res {
            warn!("publish to {} failed: {}", redis_channel, e);
        }
    }
}
