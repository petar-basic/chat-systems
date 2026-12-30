use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use tracing::{info, warn};

use shared_events::frames::{Presence, ServerFrame};
use shared_events::StreamPosition;

use crate::connection_manager::Audience;

use crate::connection_manager::ConnectionManager;

pub const SUBSCRIBED_CHANNELS: [&str; 18] = [
    "events:message",
    "events:reaction",
    "events:notification",
    "events:workspace",
    "events:conversation",
    "events:presence",
    "events:typing",
    "events:huddle",
    "events:huddle-signal",
    "events:user",
    "events:session",
    "events:channel",
    "events:later",
    "events:draft",
    "events:thread",
    "events:list",
    "events:command",
    "events:views",
];

pub async fn start_event_consumer(
    redis_url: &str,
    cm: Arc<ConnectionManager>,
    heartbeat: Arc<AtomicI64>,
) {
    let client = match redis::Client::open(redis_url) {
        Ok(c) => c,
        Err(e) => {
            warn!("Failed to connect to Redis for event consumer: {}", e);
            return;
        }
    };

    let mut pubsub = match client.get_async_pubsub().await {
        Ok(ps) => ps,
        Err(e) => {
            warn!("Failed to get pubsub connection: {}", e);
            return;
        }
    };

    let channels = SUBSCRIBED_CHANNELS;
    for ch in &channels {
        if let Err(e) = pubsub.subscribe(ch).await {
            warn!("Failed to subscribe to {}: {}", ch, e);
        }
    }

    info!("Event consumer started, subscribed to: {:?}", channels);
    heartbeat.store(crate::now_unix(), Ordering::Relaxed);

    let mut stream = pubsub.into_on_message();

    loop {
        tokio::select! {
            maybe_msg = stream.next() => {
                let Some(msg) = maybe_msg else {
                    warn!("Event consumer stream ended");
                    return;
                };
                heartbeat.store(crate::now_unix(), Ordering::Relaxed);
                metrics::counter!("realtime_events_total").increment(1);

                let payload: String = match msg.get_payload() {
                    Ok(p) => p,
                    Err(_) => continue,
                };

                let event: serde_json::Value = match serde_json::from_str(&payload) {
                    Ok(v) => v,
                    Err(_) => continue,
                };

                let event_type = event
                    .get("event_type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let event_payload = event.get("payload").cloned().unwrap_or_default();
                let position = position_of(&event);

                handle_event_for(
                    Audience::Everyone,
                    event_type,
                    &event_payload,
                    &cm,
                    position.as_ref(),
                )
                .await;
            }
            _ = tokio::time::sleep(Duration::from_secs(15)) => {
                heartbeat.store(crate::now_unix(), Ordering::Relaxed);
            }
        }
    }
}

#[cfg(test)]
pub(crate) async fn handle_event(
    event_type: &str,
    payload: &serde_json::Value,
    cm: &Arc<ConnectionManager>,
) {
    handle_event_for(Audience::Everyone, event_type, payload, cm, None).await;
}

/// The live path and the replay path are the same function. Replay only narrows
/// the audience to one connection — every visibility rule below still applies,
/// which is what stops a backlog from carrying channels the client cannot see.
pub(crate) async fn handle_event_for(
    audience: Audience,
    event_type: &str,
    payload: &serde_json::Value,
    cm: &Arc<ConnectionManager>,
    position: Option<&StreamPosition>,
) {
    // Every frame carries the position it occupies in the workspace log, live or
    // replayed, because that is what the client sends back to resume.
    let framed = |frame: &ServerFrame| -> String {
        let mut value = serde_json::to_value(frame).unwrap_or_default();
        if let (Some(position), Some(obj)) = (position, value.as_object_mut()) {
            obj.insert("stream_id".into(), serde_json::json!(position.id));
            obj.insert(
                "stream_workspace_id".into(),
                serde_json::json!(position.workspace_id),
            );
        }
        value.to_string()
    };
    let field = |name: &str| {
        payload
            .get(name)
            .and_then(|v| v.as_str())
            .and_then(|v| v.parse::<uuid::Uuid>().ok())
    };
    let thread_ids: Vec<uuid::Uuid> = ["id", "message_id", "thread_parent_id"]
        .into_iter()
        .filter_map(field)
        .collect();
    let text = |name: &str| {
        payload
            .get(name)
            .and_then(|v| v.as_str())
            .map(str::to_string)
    };

    match event_type {
        "message.created" => {
            if let Some(ch_id) = field("channel_id") {
                // Hoisted out of the payload so the badge delta is part of the
                // client contract rather than something riding along inside the
                // message body.
                let mentioned_user_ids = payload
                    .get("mentioned_user_ids")
                    .and_then(|v| v.as_array())
                    .map(|ids| {
                        ids.iter()
                            .filter_map(|v| v.as_str())
                            .filter_map(|v| v.parse().ok())
                            .collect()
                    })
                    .unwrap_or_default();
                let frame = ServerFrame::MessageNew {
                    message: payload.clone(),
                    mentioned_user_ids,
                };
                cm.broadcast_to_channel_or_thread(audience, ch_id, &thread_ids, &framed(&frame))
                    .await;
            }
        }
        "message.updated" => {
            if let Some(ch_id) = field("channel_id") {
                let frame = ServerFrame::MessageUpdated {
                    message: payload.clone(),
                };
                cm.broadcast_to_channel_or_thread(audience, ch_id, &thread_ids, &framed(&frame))
                    .await;
            }
        }
        "message.deleted" => {
            if let (Some(channel_id), Some(message_id)) = (field("channel_id"), field("message_id"))
            {
                let frame = ServerFrame::MessageDeleted {
                    message_id,
                    channel_id,
                };
                cm.broadcast_to_channel_or_thread(
                    audience,
                    channel_id,
                    &thread_ids,
                    &framed(&frame),
                )
                .await;
            }
        }
        "message.pinned" => {
            if let (Some(channel_id), Some(message_id)) = (field("channel_id"), field("message_id"))
            {
                let frame = ServerFrame::MessagePinned {
                    message_id,
                    channel_id,
                    pinned: payload
                        .get("pinned")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false),
                };
                cm.broadcast_to_channel(audience, channel_id, &framed(&frame))
                    .await;
            }
        }
        "reaction.added" => {
            if let (Some(ch_id), Some(message_id)) = (field("channel_id"), field("message_id")) {
                let frame = ServerFrame::ReactionAdded {
                    message_id,
                    reaction: payload.clone(),
                };
                cm.broadcast_to_channel_or_thread(audience, ch_id, &thread_ids, &framed(&frame))
                    .await;
            }
        }
        "reaction.removed" => {
            if let (Some(channel_id), Some(message_id), Some(user_id)) =
                (field("channel_id"), field("message_id"), field("user_id"))
            {
                let frame = ServerFrame::ReactionRemoved {
                    message_id,
                    channel_id,
                    user_id,
                    emoji: text("emoji").unwrap_or_default(),
                };
                cm.broadcast_to_channel_or_thread(
                    audience,
                    channel_id,
                    &thread_ids,
                    &framed(&frame),
                )
                .await;
            }
        }
        "workspace.deleted" => {
            if let Some(workspace_id) = field("workspace_id") {
                let frame = ServerFrame::WorkspaceDeleted {
                    workspace_id,
                    delete_type: text("delete_type").unwrap_or_default(),
                };
                cm.broadcast_to_workspace(audience, workspace_id, &framed(&frame))
                    .await;
            }
        }
        "workspace.restored" => {
            if let Some(workspace_id) = field("workspace_id") {
                let frame = ServerFrame::WorkspaceRestored { workspace_id };
                cm.broadcast_to_all(audience, &framed(&frame)).await;
            }
        }
        "workspace.emoji_changed" => {
            if let Some(workspace_id) = field("workspace_id") {
                let frame = ServerFrame::WorkspaceEmojiChanged { workspace_id };
                cm.broadcast_to_workspace(audience, workspace_id, &framed(&frame))
                    .await;
            }
        }
        "workspace.apps_changed" => {
            if let Some(workspace_id) = field("workspace_id") {
                let frame = ServerFrame::WorkspaceAppsChanged { workspace_id };
                cm.broadcast_to_workspace(audience, workspace_id, &framed(&frame))
                    .await;
            }
        }
        "notification.push" => {
            if let Some(uid) = field("user_id") {
                let frame = ServerFrame::Notification {
                    workspace_id: field("workspace_id"),
                    kind: text("kind"),
                    body: text("body"),
                    data: payload
                        .get("data")
                        .filter(|data| data.is_object())
                        .cloned()
                        .unwrap_or_else(|| serde_json::json!({})),
                };
                cm.send_to_user(audience, uid, &framed(&frame)).await;
            }
        }
        "presence.changed" => {
            let workspace_ids: Vec<uuid::Uuid> = payload
                .get("workspace_ids")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str())
                        .filter_map(|s| s.parse().ok())
                        .collect()
                })
                .unwrap_or_default();

            let status = text("status").as_deref().and_then(Presence::parse);
            if let (Some(subject_id), Some(status)) = (field("user_id"), status) {
                let frame = ServerFrame::PresenceChanged {
                    user_id: subject_id,
                    status,
                };
                cm.send_to_workspace_members(&workspace_ids, &framed(&frame));
            }
        }
        "presence.recompute" => {
            if let Some(user_id) = field("user_id") {
                if cm.has_local_connection(user_id) {
                    cm.presence_sync(user_id).await;
                }
            }
        }
        "typing.indicator" => {
            let Some(user_id) = field("user_id") else {
                return;
            };
            let is_typing = payload
                .get("is_typing")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            let Some(channel_id) = field("channel_id") else {
                return;
            };
            let frame = ServerFrame::TypingIndicator {
                channel_id,
                user_id,
                is_typing,
            };
            cm.broadcast_to_channel(audience, channel_id, &framed(&frame))
                .await;
        }
        "conversation.created" | "conversation.converted" => {
            let Some(frame) = typed(event_type, payload) else {
                return;
            };
            let msg = framed(&frame);
            for participant in participant_ids(payload) {
                cm.send_to_user(audience, participant, &msg).await;
            }
        }
        "huddle.member_joined"
        | "huddle.member_left"
        | "huddle.mute"
        | "huddle.camera"
        | "huddle.screenshare"
        | "huddle.reaction"
        | "huddle.hand"
        | "huddle.draw"
        | "huddle.drawing" => {
            let (Some(hid), Some(frame)) = (field("huddle_id"), typed(event_type, payload)) else {
                return;
            };
            cm.broadcast_to_huddle(audience, hid, &framed(&frame)).await;
        }
        "huddle.ring" if payload.get("quiet").and_then(|v| v.as_bool()) == Some(true) => {}
        "huddle.ring" => {
            let (Some(to_id), Some(frame)) = (field("to_user_id"), typed(event_type, payload))
            else {
                return;
            };
            cm.send_to_user(audience, to_id, &framed(&frame)).await;
        }
        "huddle.started" | "huddle.ended" => {
            let Some(frame) = typed(event_type, payload) else {
                return;
            };
            let msg = framed(&frame);
            if let Some(ch_id) = field("channel_id") {
                cm.broadcast_to_channel(audience, ch_id, &msg).await;
            } else {
                if let Some(init) = field("initiator_id") {
                    cm.send_to_user(audience, init, &msg).await;
                }
                if let Some(partner) = field("dm_partner_id") {
                    cm.send_to_user(audience, partner, &msg).await;
                }
            }
            if let (ServerFrame::HuddleEnded { .. }, Some(huddle_id)) = (&frame, field("huddle_id"))
            {
                for invitee in cm.huddle_invitees(huddle_id).await {
                    cm.send_to_user(audience, invitee, &msg).await;
                }
            }
        }
        "channel.read_state" => {
            let (Some(uid), Some(channel_id)) = (field("user_id"), field("channel_id")) else {
                return;
            };
            let count = |name: &str| {
                payload
                    .get(name)
                    .and_then(|v| v.as_i64())
                    .and_then(|v| i32::try_from(v).ok())
                    .unwrap_or(0)
            };
            let frame = ServerFrame::ChannelReadState {
                channel_id,
                workspace_id: field("workspace_id"),
                unread_count: count("unread_count"),
                mention_count: count("mention_count"),
                last_read_message_id: field("last_read_message_id"),
            };
            cm.send_to_user(audience, uid, &framed(&frame)).await;
        }
        "command.response" => {
            let (Some(uid), Some(channel_id)) = (field("user_id"), field("channel_id")) else {
                return;
            };
            let frame = ServerFrame::CommandResponse {
                channel_id,
                thread_parent_id: field("thread_parent_id"),
                command: text("command").unwrap_or_default(),
                response_type: text("response_type").unwrap_or_default(),
                text: text("text").unwrap_or_default(),
            };
            cm.send_to_user(audience, uid, &framed(&frame)).await;
        }
        "user.instance_role_changed" => {
            let (Some(uid), Some(role)) = (field("user_id"), text("role")) else {
                return;
            };
            let frame = ServerFrame::InstanceRoleChanged { role };
            cm.send_to_user(audience, uid, &framed(&frame)).await;
        }
        "later.updated" => {
            let (Some(uid), Some(workspace_id)) = (field("user_id"), field("workspace_id")) else {
                return;
            };
            let frame = ServerFrame::LaterUpdated { workspace_id };
            cm.send_to_user(audience, uid, &framed(&frame)).await;
        }
        "views.changed" | "views.home_changed" => {
            let (Some(uid), Some(frame)) = (field("user_id"), typed(event_type, payload)) else {
                return;
            };
            cm.send_to_user(audience, uid, &framed(&frame)).await;
        }
        "draft.updated" => {
            let (Some(uid), Some(frame)) = (field("user_id"), typed(event_type, payload)) else {
                return;
            };
            cm.send_to_user(audience, uid, &framed(&frame)).await;
        }
        "thread.read_state" => {
            let (Some(uid), Some(root_message_id), Some(workspace_id)) = (
                field("user_id"),
                field("root_message_id"),
                field("workspace_id"),
            ) else {
                return;
            };
            let frame = ServerFrame::ThreadReadState {
                root_message_id,
                workspace_id,
                following: payload
                    .get("following")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                unread_count: payload
                    .get("unread_count")
                    .and_then(|v| v.as_i64())
                    .and_then(|v| i32::try_from(v).ok())
                    .unwrap_or(0),
            };
            cm.send_to_user(audience, uid, &framed(&frame)).await;
        }
        "channel.updated" => {
            let (Some(channel_id), Some(frame)) = (field("channel_id"), typed(event_type, payload))
            else {
                return;
            };
            cm.broadcast_to_channel(audience, channel_id, &framed(&frame))
                .await;
        }
        "channel.privacy_changed" => {
            let (Some(workspace_id), Some(frame)) =
                (field("workspace_id"), typed(event_type, payload))
            else {
                return;
            };
            cm.broadcast_to_workspace(audience, workspace_id, &framed(&frame))
                .await;
        }
        "channel.member_removed" => {
            let (Some(uid), Some(ch_id)) = (field("user_id"), field("channel_id")) else {
                return;
            };
            cm.leave_channel_for_user(uid, ch_id);
            let notice = ServerFrame::ChannelAccessRevoked {
                channel_id: ch_id,
                workspace_id: field("workspace_id"),
            };
            cm.send_to_user(audience, uid, &framed(&notice)).await;
        }
        "workspace.member_removed" => {
            let (Some(uid), Some(ws_id)) = (field("user_id"), field("workspace_id")) else {
                return;
            };
            cm.leave_workspace_for_user(uid, ws_id);
            cm.presence_leave_workspace(uid, ws_id).await;
            let reason = payload
                .get("reason")
                .and_then(|r| serde_json::from_value(r.clone()).ok())
                .unwrap_or_default();
            let notice = ServerFrame::WorkspaceAccessRevoked {
                workspace_id: ws_id,
                reason,
            };
            cm.send_to_user(audience, uid, &framed(&notice)).await;
            let changed = ServerFrame::WorkspaceMembersChanged {
                workspace_id: ws_id,
            };
            cm.broadcast_to_workspace(audience, ws_id, &framed(&changed))
                .await;
        }
        "workspace.member_joined" => {
            let (Some(uid), Some(ws_id)) = (field("user_id"), field("workspace_id")) else {
                return;
            };
            let joined = ServerFrame::WorkspaceJoined {
                workspace_id: ws_id,
            };
            cm.send_to_user(audience, uid, &framed(&joined)).await;
            let changed = ServerFrame::WorkspaceMembersChanged {
                workspace_id: ws_id,
            };
            cm.broadcast_to_workspace(audience, ws_id, &framed(&changed))
                .await;
        }
        "list.upserted"
        | "list.deleted"
        | "list.columns_changed"
        | "list.views_changed"
        | "list.item_upserted"
        | "list.item_deleted"
        | "list.comment_upserted"
        | "list.comment_deleted" => {
            let Some(frame) = typed(event_type, payload) else {
                return;
            };
            match (field("channel_id"), field("owner_id")) {
                (Some(channel_id), _) => {
                    cm.broadcast_to_channel(audience, channel_id, &framed(&frame))
                        .await;
                }
                (None, Some(owner_id)) => {
                    cm.send_to_user(audience, owner_id, &framed(&frame)).await;
                }
                (None, None) => {}
            }
        }
        "user.suspended" => {
            if let Some(uid) = field("user_id") {
                cm.disconnect_user(uid, "account suspended");
            }
        }
        "session.revoked" => {
            let Some(uid) = field("user_id") else { return };
            let except = field("except_jti");
            let reason = payload
                .get("reason")
                .and_then(|v| v.as_str())
                .unwrap_or("session revoked");
            cm.disconnect_user_except(uid, except, reason);
        }
        _ => {
            tracing::debug!("Unhandled event type: {}", event_type);
        }
    }
}

fn position_of(event: &serde_json::Value) -> Option<StreamPosition> {
    let text = |name: &str| event.get(name).and_then(|v| v.as_str());
    Some(StreamPosition {
        workspace_id: text("stream_workspace_id")?.parse().ok()?,
        id: text("stream_id")?.to_string(),
    })
}

fn participant_ids(payload: &serde_json::Value) -> Vec<uuid::Uuid> {
    payload
        .get("participant_ids")
        .and_then(|v| v.as_array())
        .map(|ids| {
            ids.iter()
                .filter_map(|v| v.as_str())
                .filter_map(|v| v.parse::<uuid::Uuid>().ok())
                .collect()
        })
        .unwrap_or_default()
}

/// A payload that does not read back as its frame is a producer bug, and the
/// place to find out is the gateway log rather than a client that quietly
/// ignores a shape it does not understand.
fn typed(event_type: &str, payload: &serde_json::Value) -> Option<ServerFrame> {
    match ServerFrame::from_event(event_type, payload) {
        Ok(frame) => Some(frame),
        Err(e) => {
            tracing::warn!(
                "event {} does not match its frame, dropped: {}",
                event_type,
                e
            );
            None
        }
    }
}
