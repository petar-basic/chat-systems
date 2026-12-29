use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::ws::{CloseFrame, Message, WebSocket};
use futures_util::stream::{SplitSink, StreamExt};
use futures_util::SinkExt;
use tokio::sync::{mpsc, oneshot};
use tokio::time::interval;
use tracing::{info, warn};

use shared_events::frames::{Presence, PresenceEntry, ServerFrame};

use crate::connection_manager::{Audience, HuddleHold, HuddleJoin, HuddleLeave};
use uuid::Uuid;

use crate::connection_manager::{
    ConnectionManager, BACKPRESSURE_CLOSE_CODE, DRAW_MAX_POINTS, WRITER_CHANNEL_CAP,
};

const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(30);
const PONG_TIMEOUT: Duration = Duration::from_secs(90);
const ACTIVITY_GRACE: Duration = Duration::from_secs(5);

/// Inbound frames are cheap for the client and not for us: every subscribe,
/// join and typing frame costs a database round trip. Bound them per socket.
const INBOUND_PER_SEC: f32 = 20.0;
const INBOUND_BURST: f32 = 40.0;
const TYPING_COALESCE: Duration = Duration::from_secs(3);
const INBOUND_FLOOD_CLOSE_CODE: u16 = 4002;
/// A cap on one frame, so the batch cannot become the flood it replaced.
const MAX_JOINS_PER_FRAME: usize = 1_000;
const SHUTDOWN_HOLDS_AT_ONCE: usize = 16;
pub(crate) const WRITER_CLOSE_WAIT: Duration = Duration::from_secs(2);

pub(crate) struct InboundState {
    tokens: f32,
    last_refill: Instant,
    last_typing: std::collections::HashMap<Uuid, Instant>,
    active: bool,
    pub(crate) presence_workspaces: Vec<Uuid>,
}

impl InboundState {
    pub(crate) fn new() -> Self {
        Self {
            tokens: INBOUND_BURST,
            last_refill: Instant::now(),
            last_typing: std::collections::HashMap::new(),
            active: false,
            presence_workspaces: Vec::new(),
        }
    }

    fn allow(&mut self) -> bool {
        let now = Instant::now();
        self.tokens = (self.tokens
            + now.duration_since(self.last_refill).as_secs_f32() * INBOUND_PER_SEC)
            .min(INBOUND_BURST);
        self.last_refill = now;
        if self.tokens < 1.0 {
            return false;
        }
        self.tokens -= 1.0;
        true
    }

    /// A client that keeps typing re-sends `typing.start` every few keystrokes.
    /// Republishing each one costs a membership lookup and a fan-out for no
    /// change in what anyone sees.
    fn should_publish_typing(&mut self, channel_id: Uuid) -> bool {
        let now = Instant::now();
        match self.last_typing.get(&channel_id) {
            Some(last) if now.duration_since(*last) < TYPING_COALESCE => false,
            _ => {
                self.last_typing.insert(channel_id, now);
                true
            }
        }
    }

    fn forget_typing(&mut self, channel_id: Uuid) {
        self.last_typing.remove(&channel_id);
    }
}

impl Default for InboundState {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) fn spawn_writer(
    mut sink: SplitSink<WebSocket, Message>,
    mut rx: mpsc::Receiver<Message>,
) -> (tokio::task::JoinHandle<()>, oneshot::Sender<CloseFrame>) {
    let (close_now, closing) = oneshot::channel();
    let writer = tokio::spawn(async move {
        let close = tokio::select! {
            biased;
            Ok(close) = closing => Some(close),
            () = write_queued(&mut sink, &mut rx) => None,
        };
        if let Some(close) = close {
            let _ = sink.send(Message::Close(Some(close))).await;
        }
        let _ = sink.close().await;
    });
    (writer, close_now)
}

async fn write_queued(sink: &mut SplitSink<WebSocket, Message>, rx: &mut mpsc::Receiver<Message>) {
    while let Some(msg) = rx.recv().await {
        let is_close = matches!(msg, Message::Close(_));
        if sink.send(msg).await.is_err() || is_close {
            break;
        }
    }
}

struct ConnGuard {
    conn_id: Uuid,
    cm: Arc<ConnectionManager>,
    cleaned: bool,
}

impl Drop for ConnGuard {
    fn drop(&mut self) {
        if !self.cleaned {
            self.cm.remove_connection(&self.conn_id);
            warn!("ConnGuard drop fallback cleanup for conn={}", self.conn_id);
        }
    }
}

pub async fn handle_ws(socket: WebSocket, claims: crate::Claims, cm: Arc<ConnectionManager>) {
    let user_id = claims.sub;
    let exp = claims.exp;
    let conn_id = Uuid::new_v4();
    let (sink, mut receiver) = socket.split();

    let (tx, rx) = mpsc::channel::<Message>(WRITER_CHANNEL_CAP);
    let (mut writer, close_now) = spawn_writer(sink, rx);

    let mut dropped = cm.add_connection(conn_id, user_id, claims.jti, tx.clone());

    let mut guard = ConnGuard {
        conn_id,
        cm: cm.clone(),
        cleaned: false,
    };

    info!("WS connected: user={}, conn={}", user_id, conn_id);

    let mut inbound = InboundState::new();
    inbound.presence_workspaces = cm.user_workspace_ids(user_id).await;

    cm.presence_set_online(user_id, &inbound.presence_workspaces)
        .await;
    cm.presence_arrived(user_id).await;
    cm.presence_sync(user_id).await;

    let hello = ServerFrame::Hello {
        user_id,
        connection_id: conn_id,
    };
    let _ = tx.try_send(Message::Text(frame_text(&hello).into()));

    let mut heartbeat = interval(HEARTBEAT_INTERVAL);
    heartbeat.tick().await;

    let mut last_pong = Instant::now();
    let token_deadline = exp_to_deadline(exp);

    loop {
        tokio::select! {
            maybe_msg = receiver.next() => {
                match maybe_msg {
                    Some(Ok(Message::Text(text))) => {
                        last_pong = Instant::now();
                        let handled = handle_client_message(text.as_str(), &conn_id, user_id, &cm, &mut inbound).await;
                        if handled == Inbound::Flooded {
                            metrics::counter!("realtime_inbound_dropped_total").increment(1);
                            warn!(
                                "WS inbound flood, closing connection user={} conn={}",
                                user_id, conn_id
                            );
                            let _ = tx.try_send(Message::Close(Some(CloseFrame {
                                code: INBOUND_FLOOD_CLOSE_CODE,
                                reason: "too many messages".into(),
                            })));
                            break;
                        }
                    }
                    Some(Ok(Message::Pong(_))) => {
                        last_pong = Instant::now();
                    }
                    Some(Ok(Message::Ping(_))) => {
                        last_pong = Instant::now();
                    }
                    Some(Ok(Message::Close(_))) => break,
                    Some(Ok(_)) => {}
                    Some(Err(_)) => break,
                    None => break,
                }
            }

            _ = heartbeat.tick() => {
                if last_pong.elapsed() > PONG_TIMEOUT {
                    warn!(
                        "WS pong timeout, closing dead connection user={} conn={}",
                        user_id, conn_id
                    );
                    break;
                }
                if Instant::now() >= token_deadline {
                    info!(
                        "WS token expired, closing connection user={} conn={}",
                        user_id, conn_id
                    );
                    break;
                }
                if tx.try_send(Message::Ping(Default::default())).is_err() {
                    warn!(
                        "WS writer channel closed/full on heartbeat, closing conn={}",
                        conn_id
                    );
                    break;
                }
                cm.presence_refresh(user_id, &inbound.presence_workspaces).await;
                renew_activity(&cm, user_id, conn_id, &inbound, last_pong).await;
                cm.presence_sync(user_id).await;
                cm.huddle_redis_refresh_conn(&conn_id, user_id).await;
            }

            _ = &mut dropped => {
                warn!(
                    "WS dropped by the node, closing connection user={} conn={}",
                    user_id, conn_id
                );
                let _ = close_now.send(CloseFrame {
                    code: BACKPRESSURE_CLOSE_CODE,
                    reason: "too far behind".into(),
                });
                break;
            }
        }
    }

    cleanup(&cm, &conn_id, user_id, &inbound.presence_workspaces).await;
    guard.cleaned = true;
    drop(tx);
    if tokio::time::timeout(WRITER_CLOSE_WAIT, &mut writer)
        .await
        .is_err()
    {
        writer.abort();
    }

    info!("WS disconnected: user={}, conn={}", user_id, conn_id);
}

pub(crate) async fn renew_activity(
    cm: &ConnectionManager,
    user_id: Uuid,
    conn_id: Uuid,
    inbound: &InboundState,
    last_pong: Instant,
) {
    if inbound.active {
        cm.activity_set(
            user_id,
            conn_id,
            last_pong.elapsed() <= HEARTBEAT_INTERVAL + ACTIVITY_GRACE,
        )
        .await;
    }
}

pub(crate) async fn cleanup(
    cm: &Arc<ConnectionManager>,
    conn_id: &Uuid,
    user_id: Uuid,
    presence_workspaces: &[Uuid],
) {
    let huddles = cm.huddle_ids_for_conn(conn_id);
    let removed = cm.remove_connection(conn_id);
    cm.activity_set(user_id, *conn_id, false).await;

    for huddle_id in huddles {
        hold_huddle_leave(cm, huddle_id, user_id, *conn_id).await;
    }

    if let Some((uid, was_last)) = removed {
        if was_last {
            let fully_offline = cm.presence_clear(uid, presence_workspaces).await;
            if fully_offline {
                let _ = cm.presence_settle(uid, Presence::Offline).await;
            }
        }
    }
}

async fn hold_huddle_leave(
    cm: &Arc<ConnectionManager>,
    huddle_id: Uuid,
    user_id: Uuid,
    conn_id: Uuid,
) {
    let others_here = cm.huddle_sockets_local(user_id, huddle_id);
    let hold = cm
        .huddle_redis_hold_leave(huddle_id, user_id, conn_id, &others_here)
        .await;
    if hold != HuddleHold::Refused || !others_here.is_empty() {
        return;
    }
    cm.huddle_redis_leave(huddle_id, user_id, conn_id, None, &[])
        .await;
    cm.publish_huddle(
        "huddle.member_left",
        serde_json::json!({ "huddle_id": huddle_id, "user_id": user_id }),
    )
    .await;
}

pub(crate) async fn hold_huddles_for_shutdown(cm: &Arc<ConnectionManager>) -> usize {
    let sockets = cm.stop_admitting_to_huddles();
    let held = sockets.len();
    futures_util::stream::iter(sockets)
        .for_each_concurrent(SHUTDOWN_HOLDS_AT_ONCE, |socket| async move {
            hold_huddle_leave(cm, socket.huddle_id, socket.user_id, socket.conn_id).await;
        })
        .await;
    held
}

pub(crate) async fn keep_finishing_held_leaves(
    cm: Arc<ConnectionManager>,
    startup_wait: Duration,
    every: Duration,
) {
    tokio::time::sleep(startup_wait).await;
    let mut tick = interval(every);
    loop {
        tick.tick().await;
        finish_held_leaves(&cm).await;
    }
}

pub(crate) async fn finish_held_leaves(cm: &Arc<ConnectionManager>) {
    for held in cm.huddle_redis_due_leaves().await {
        if !cm.huddle_redis_end_hold(&held).await {
            continue;
        }
        cm.publish_huddle_that_happened(
            "huddle.member_left",
            serde_json::json!({ "huddle_id": held.huddle_id, "user_id": held.user_id }),
            held.held_for,
        )
        .await;
        info!(
            "User {} did not return to huddle {}",
            held.user_id, held.huddle_id
        );
    }
}

fn exp_to_deadline(exp: i64) -> Instant {
    let remaining = exp - chrono::Utc::now().timestamp();
    if remaining <= 0 {
        Instant::now()
    } else {
        Instant::now() + Duration::from_secs(remaining as u64)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Inbound {
    Handled,
    Flooded,
}

pub(crate) async fn handle_client_message(
    text: &str,
    conn_id: &Uuid,
    user_id: Uuid,
    cm: &Arc<ConnectionManager>,
    inbound: &mut InboundState,
) -> Inbound {
    let msg: serde_json::Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(_) => {
            if !inbound.allow() {
                return Inbound::Flooded;
            }
            warn!("Invalid JSON from client: {}", text);
            return Inbound::Handled;
        }
    };

    let msg_type = msg.get("type").and_then(|v| v.as_str()).unwrap_or("");

    if msg_type == "huddle.draw" {
        if cm.allow_draw(user_id) {
            relay_draw(&msg, user_id, cm).await;
        } else {
            metrics::counter!("realtime_draw_dropped_total").increment(1);
        }
        return Inbound::Handled;
    }
    if !inbound.allow() {
        return Inbound::Flooded;
    }
    route_client_message(&msg, msg_type, conn_id, user_id, cm, inbound).await;
    Inbound::Handled
}

async fn route_client_message(
    msg: &serde_json::Value,
    msg_type: &str,
    conn_id: &Uuid,
    user_id: Uuid,
    cm: &Arc<ConnectionManager>,
    inbound: &mut InboundState,
) {
    match msg_type {
        "subscribe" => {
            if let Some(ws_id) = msg.get("workspace_id").and_then(|v| v.as_str()) {
                if let Ok(ws_id) = ws_id.parse::<Uuid>() {
                    if !cm.is_workspace_member(ws_id, user_id).await {
                        warn!(
                            "Denied subscribe: user {} is not a member of workspace {}",
                            user_id, ws_id
                        );
                        return;
                    }
                    cm.subscribe_workspace(conn_id, ws_id);
                    info!("User {} subscribed to workspace {}", user_id, ws_id);

                    // The client sends back the last position it processed, so
                    // a socket that dropped for thirty seconds gets the gap
                    // rather than a refetch of whatever happens to be open.
                    let resume = msg.get("last_event_id").and_then(|v| v.as_str());
                    let sync = match resume {
                        Some(last_id) if !last_id.is_empty() => {
                            crate::replay::replay_workspace(cm, *conn_id, ws_id, last_id).await
                        }
                        _ => crate::replay::Replay::Caught {
                            events: 0,
                            last_id: crate::replay::current_tail(cm, ws_id).await,
                        },
                    };

                    let frame = match sync {
                        crate::replay::Replay::RefetchRequired => {
                            ServerFrame::SyncRefetchRequired {
                                workspace_id: ws_id,
                            }
                        }
                        crate::replay::Replay::Caught { events, last_id } => {
                            ServerFrame::SyncComplete {
                                workspace_id: ws_id,
                                replayed: events,
                                last_event_id: last_id,
                            }
                        }
                    };
                    cm.send_to_conn(*conn_id, &frame_text(&frame));

                    if !inbound.presence_workspaces.contains(&ws_id) {
                        inbound.presence_workspaces.push(ws_id);
                    }
                    cm.presence_set_online(user_id, &[ws_id]).await;
                    cm.presence_arrived(user_id).await;
                    let online = cm.online_users_in_workspace(ws_id).await;
                    let statuses = cm.presence_of_connected(&online).await;
                    let own = statuses
                        .iter()
                        .find(|(id, _)| *id == user_id)
                        .map_or(Presence::Online, |(_, presence)| *presence);
                    let batch = ServerFrame::PresenceBatch {
                        users: statuses
                            .into_iter()
                            .map(|(user_id, status)| PresenceEntry { user_id, status })
                            .collect(),
                    };
                    cm.send_to_user(Audience::Everyone, user_id, &frame_text(&batch))
                        .await;

                    if !cm.presence_settle(user_id, own).await {
                        cm.publish_presence(user_id, own).await;
                    }
                }
            }
        }
        // One frame for however many channels the client can see. A workspace
        // with hundreds of them used to mean hundreds of frames at connect,
        // which the inbound flood guard rightly closed the socket over — the
        // client was cut off by the very act of arriving.
        "channel.join" => {
            let requested: Vec<Uuid> = msg
                .get("channel_ids")
                .and_then(|v| v.as_array())
                .map(|ids| {
                    ids.iter()
                        .filter_map(|id| id.as_str()?.parse::<Uuid>().ok())
                        .take(MAX_JOINS_PER_FRAME)
                        .collect()
                })
                .unwrap_or_default();
            if requested.is_empty() {
                return;
            }

            let allowed = cm.channel_memberships(&requested, user_id).await;
            if allowed.len() < requested.len() {
                warn!(
                    "Denied {} of {} channel.join ids: user {} is not a member",
                    requested.len() - allowed.len(),
                    requested.len(),
                    user_id
                );
            }
            for ch_id in &allowed {
                cm.join_channel(conn_id, *ch_id);
            }
            info!("User {} joined {} channels", user_id, allowed.len());
        }
        "channel.leave" => {
            if let Some(ch_id) = msg.get("channel_id").and_then(|v| v.as_str()) {
                if let Ok(ch_id) = ch_id.parse::<Uuid>() {
                    inbound.forget_typing(ch_id);
                    cm.leave_channel(conn_id, ch_id);
                    info!("User {} left channel {}", user_id, ch_id);
                }
            }
        }
        "typing.start" => {
            if let Some(ch_id) = msg_uuid(msg, "channel_id") {
                if !inbound.should_publish_typing(ch_id) {
                    return;
                }
                if !cm.is_subscribed_to_channel(conn_id, ch_id) {
                    warn!(
                        "Denied typing.start: user {} is not a member of channel {}",
                        user_id, ch_id
                    );
                    return;
                }
                cm.publish_typing(ch_id, user_id, true).await;
            }
        }
        "typing.stop" => {
            if let Some(ch_id) = msg_uuid(msg, "channel_id") {
                inbound.forget_typing(ch_id);
                if !cm.is_subscribed_to_channel(conn_id, ch_id) {
                    warn!(
                        "Denied typing.stop: user {} is not a member of channel {}",
                        user_id, ch_id
                    );
                    return;
                }
                cm.publish_typing(ch_id, user_id, false).await;
            }
        }
        "huddle.join" => {
            let Some(huddle_id) = msg_uuid(msg, "huddle_id") else {
                return;
            };
            let Some(seat) = cm.huddle_seat(huddle_id, user_id).await else {
                warn!(
                    "Denied huddle.join: user {} not authorized for huddle {}",
                    user_id, huddle_id
                );
                return;
            };
            if seat.ended {
                let ended = ServerFrame::HuddleEnded {
                    huddle_id,
                    workspace_id: seat.workspace_id,
                    channel_id: None,
                    dm_partner_id: None,
                    initiator_id: None,
                };
                cm.send_to_conn(*conn_id, &frame_text(&ended));
                info!("User {} told huddle {} has ended", user_id, huddle_id);
                return;
            }
            if cm.is_closing() {
                return;
            }
            let join = cm
                .huddle_redis_try_join(huddle_id, user_id, *conn_id, replaced_socket(msg, conn_id))
                .await;
            if let HuddleJoin::Full { limit } = join {
                let full = ServerFrame::HuddleFull { huddle_id, limit };
                cm.send_to_conn(*conn_id, &frame_text(&full));
                info!(
                    "User {} turned away from full huddle {}",
                    user_id, huddle_id
                );
                return;
            }
            cm.join_huddle(conn_id, huddle_id);
            if let Some(thread) = cm.huddle_thread(huddle_id).await {
                cm.hear_huddle_thread(conn_id, huddle_id, thread);
            }
            let joined = serde_json::json!({ "huddle_id": huddle_id, "user_id": user_id });
            if join == HuddleJoin::Resumed {
                cm.announce_huddle("huddle.member_joined", joined).await;
            } else {
                cm.publish_huddle("huddle.member_joined", joined).await;
            }
            let members = cm.huddle_redis_members(huddle_id).await;
            let snapshot = ServerFrame::HuddleMembers {
                huddle_id,
                user_ids: members,
            };
            cm.send_to_user(Audience::Everyone, user_id, &frame_text(&snapshot))
                .await;
            info!("User {} joined huddle {}", user_id, huddle_id);
        }
        "huddle.leave" => {
            let Some(huddle_id) = msg_uuid(msg, "huddle_id") else {
                return;
            };
            let was_let_in = cm.leave_huddle(conn_id, huddle_id);
            let others_here = cm.huddle_sockets_local(user_id, huddle_id);
            let leave = cm
                .huddle_redis_leave(
                    huddle_id,
                    user_id,
                    *conn_id,
                    replaced_socket(msg, conn_id),
                    &others_here,
                )
                .await;
            if let HuddleLeave::Left { was_held } = leave {
                if was_let_in || was_held {
                    cm.publish_huddle(
                        "huddle.member_left",
                        serde_json::json!({ "huddle_id": huddle_id, "user_id": user_id }),
                    )
                    .await;
                }
            }
            info!("User {} left huddle {}", user_id, huddle_id);
        }
        "huddle.mute" => {
            let Some(huddle_id) = msg_uuid(msg, "huddle_id") else {
                return;
            };
            if !cm.huddle_redis_is_member(huddle_id, user_id).await {
                return;
            }
            let audio_muted = msg
                .get("audio_muted")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            cm.publish_huddle(
                "huddle.mute",
                serde_json::json!({
                    "huddle_id": huddle_id,
                    "user_id": user_id,
                    "audio_muted": audio_muted,
                }),
            )
            .await;
        }
        "huddle.camera" => {
            let Some(huddle_id) = msg_uuid(msg, "huddle_id") else {
                return;
            };
            if !cm.huddle_redis_is_member(huddle_id, user_id).await {
                return;
            }
            let camera_on = msg
                .get("camera_on")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            cm.publish_huddle(
                "huddle.camera",
                serde_json::json!({
                    "huddle_id": huddle_id,
                    "user_id": user_id,
                    "camera_on": camera_on,
                }),
            )
            .await;
        }
        "huddle.screenshare" => {
            let Some(huddle_id) = msg_uuid(msg, "huddle_id") else {
                return;
            };
            if !cm.huddle_redis_is_member(huddle_id, user_id).await {
                return;
            }
            let sharing = msg
                .get("sharing")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            cm.huddle_redis_screen(huddle_id, user_id, sharing).await;
            cm.publish_huddle(
                "huddle.screenshare",
                serde_json::json!({
                    "huddle_id": huddle_id,
                    "user_id": user_id,
                    "sharing": sharing,
                }),
            )
            .await;
        }
        "huddle.reaction" => {
            let Some(huddle_id) = msg_uuid(msg, "huddle_id") else {
                return;
            };
            let Some(emoji) = msg.get("emoji").and_then(|v| v.as_str()) else {
                return;
            };
            if emoji.chars().count() > 8 || !cm.huddle_redis_is_member(huddle_id, user_id).await {
                return;
            }
            cm.publish_huddle(
                "huddle.reaction",
                serde_json::json!({
                    "huddle_id": huddle_id,
                    "user_id": user_id,
                    "emoji": emoji,
                }),
            )
            .await;
        }
        "huddle.hand" => {
            let Some(huddle_id) = msg_uuid(msg, "huddle_id") else {
                return;
            };
            if !cm.huddle_redis_is_member(huddle_id, user_id).await {
                return;
            }
            let raised = msg
                .get("raised")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            cm.publish_huddle(
                "huddle.hand",
                serde_json::json!({
                    "huddle_id": huddle_id,
                    "user_id": user_id,
                    "raised": raised,
                }),
            )
            .await;
        }
        "huddle.drawing" => {
            let Some(huddle_id) = msg_uuid(msg, "huddle_id") else {
                return;
            };
            let Some(enabled) = msg.get("enabled").and_then(serde_json::Value::as_bool) else {
                return;
            };
            if !cm.huddle_redis_is_member(huddle_id, user_id).await
                || !cm
                    .huddle_redis_set_drawing(huddle_id, user_id, enabled)
                    .await
            {
                return;
            }
            cm.publish_huddle(
                "huddle.drawing",
                serde_json::json!({
                    "huddle_id": huddle_id,
                    "user_id": user_id,
                    "enabled": enabled,
                }),
            )
            .await;
        }
        "activity" => {
            let active = msg.get("active").and_then(|v| v.as_bool()).unwrap_or(false);
            inbound.active = active;
            cm.activity_set(user_id, *conn_id, active).await;
            cm.presence_sync(user_id).await;
        }
        "ping" => {
            cm.send_to_user(Audience::Everyone, user_id, &frame_text(&ServerFrame::Pong))
                .await;
        }
        _ => {
            warn!("Unknown client message type: {}", msg_type);
        }
    }
}

async fn relay_draw(msg: &serde_json::Value, user_id: Uuid, cm: &Arc<ConnectionManager>) {
    let (Some(huddle_id), Some(sharer_id)) =
        (msg_uuid(msg, "huddle_id"), msg_uuid(msg, "sharer_id"))
    else {
        return;
    };
    let Some(stroke) = msg
        .get("stroke")
        .and_then(serde_json::Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
    else {
        return;
    };
    let done = msg
        .get("done")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let Some(points) = msg.get("points").and_then(draw_points) else {
        return;
    };
    if points.is_empty() && !done {
        return;
    }
    if !cm
        .huddle_redis_may_draw(huddle_id, user_id, sharer_id)
        .await
    {
        return;
    }
    cm.publish_huddle(
        "huddle.draw",
        serde_json::json!({
            "huddle_id": huddle_id,
            "user_id": user_id,
            "sharer_id": sharer_id,
            "stroke": stroke,
            "points": points,
            "done": done,
        }),
    )
    .await;
}

fn draw_points(value: &serde_json::Value) -> Option<Vec<[f64; 2]>> {
    let raw = value.as_array()?;
    if raw.len() > DRAW_MAX_POINTS {
        return None;
    }
    raw.iter()
        .map(|point| {
            let pair = point.as_array()?;
            let [x, y] = pair.as_slice() else {
                return None;
            };
            let unit = |v: &serde_json::Value| v.as_f64().filter(|n| (0.0..=1.0).contains(n));
            Some([unit(x)?, unit(y)?])
        })
        .collect()
}

fn msg_uuid(msg: &serde_json::Value, key: &str) -> Option<Uuid> {
    msg.get(key)
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse::<Uuid>().ok())
}

fn replaced_socket(msg: &serde_json::Value, conn_id: &Uuid) -> Option<Uuid> {
    msg_uuid(msg, "replaces_connection_id").filter(|replaced| replaced != conn_id)
}

fn frame_text(frame: &ServerFrame) -> String {
    serde_json::to_string(frame).unwrap_or_default()
}
