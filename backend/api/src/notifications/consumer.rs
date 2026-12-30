use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use redis::AsyncCommands;
use tracing::{info, warn};

use shared_events::Event;

use super::models::{NotificationData, NotificationType, NotifyLevel, Recipient};
use super::repo::NotificationRepo;
use crate::messaging::stream_group::StreamGroup;
use crate::push::sender::{PushPayload, PushSender};

pub const RING_MAX_AGE: chrono::Duration = chrono::Duration::seconds(60);
const ITEM_TITLE_MAX_CHARS: usize = 120;

pub async fn start_consumer(
    redis_url: &str,
    app_state: Arc<crate::state::AppState>,
    repo: Arc<NotificationRepo>,
    push: Arc<PushSender>,
) {
    let Some(mut group) = StreamGroup::connect(redis_url, "notifications").await else {
        return;
    };
    let mut pub_conn = group.connection();

    info!("Notification consumer started");

    loop {
        for delivery in group.next_batch().await {
            let handled = handle(&app_state, &repo, &push, &mut pub_conn, &delivery.event).await;
            group.settle(&delivery, handled).await;
        }
    }
}

#[must_use]
pub async fn handle(
    state: &crate::state::AppState,
    repo: &NotificationRepo,
    push: &PushSender,
    pub_conn: &mut redis::aio::ConnectionManager,
    event: &Event,
) -> bool {
    match event.event_type.as_str() {
        "message.created" => {
            notify_message(state, repo, push, pub_conn, event.id, &event.payload).await
        }
        "huddle.ring" => {
            notify_ring(state, repo, push, pub_conn, event).await;
            true
        }
        "list.comment_upserted" | "list.assigned" => {
            notify_list(state, repo, push, pub_conn, event).await
        }
        _ => true,
    }
}

pub struct Notice {
    pub activity: Option<NotificationType>,
    pub kind: &'static str,
    pub email: bool,
}

#[derive(Clone, Copy)]
pub struct Origin<'a> {
    pub workspace_id: Option<uuid::Uuid>,
    pub channel_uuid: Option<uuid::Uuid>,
    pub message_id: Option<&'a str>,
    pub thread_parent_id: Option<&'a str>,
    pub in_channel: bool,
    pub sender_id: Option<&'a str>,
    pub content: &'a str,
    pub list_item: Option<(uuid::Uuid, uuid::Uuid)>,
}

impl<'a> Origin<'a> {
    fn of(payload: &'a serde_json::Value, content: &'a str) -> Self {
        let text = |name: &str| payload.get(name).and_then(|v| v.as_str());
        Self {
            workspace_id: text("workspace_id").and_then(|v| v.parse().ok()),
            channel_uuid: text("channel_id").and_then(|v| v.parse().ok()),
            message_id: text("id"),
            thread_parent_id: text("thread_parent_id"),
            in_channel: also_in_channel(payload),
            sender_id: text("user_id"),
            content,
            list_item: None,
        }
    }

    fn data(&self, names: &Names) -> NotificationData {
        let uuid = |v: Option<&str>| v.and_then(|v| v.parse().ok());
        NotificationData {
            channel_id: self.channel_uuid,
            message_id: uuid(self.message_id),
            thread_parent_id: uuid(self.thread_parent_id),
            in_channel: self.in_channel,
            list_id: self.list_item.map(|(list_id, _)| list_id),
            item_id: self.list_item.map(|(_, item_id)| item_id),
            sender_name: names.sender.clone(),
            channel_name: names.channel.clone(),
            ..Default::default()
        }
    }
}

fn also_in_channel(payload: &serde_json::Value) -> bool {
    payload
        .pointer("/metadata/also_in_channel")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

fn mentioned_ids(payload: &serde_json::Value) -> Vec<uuid::Uuid> {
    ids_in(payload, "mentioned_user_ids")
}

fn ids_in(payload: &serde_json::Value, key: &str) -> Vec<uuid::Uuid> {
    payload
        .get(key)
        .and_then(|v| v.as_array())
        .map(|ids| {
            ids.iter()
                .filter_map(|id| id.as_str().and_then(|v| v.parse().ok()))
                .collect()
        })
        .unwrap_or_default()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Mention,
    Reply,
    Direct,
    Keyword,
    Message,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Signals {
    pub mentioned: bool,
    pub following: bool,
    pub keyword: bool,
    pub in_thread: bool,
}

pub fn reason_for(recipient: &Recipient, signals: Signals) -> Option<Reason> {
    if recipient.muted || recipient.level == NotifyLevel::Nothing {
        return None;
    }
    let everything = recipient.level == NotifyLevel::All && !signals.in_thread;
    if signals.mentioned {
        Some(Reason::Mention)
    } else if signals.following {
        Some(Reason::Reply)
    } else if everything && recipient.direct {
        Some(Reason::Direct)
    } else if signals.keyword {
        Some(Reason::Keyword)
    } else if everything {
        Some(Reason::Message)
    } else {
        None
    }
}

struct Names {
    sender: Option<String>,
    channel: Option<String>,
}

impl Names {
    async fn of(state: &crate::state::AppState, origin: &Origin<'_>) -> Self {
        let sender = match (
            origin.workspace_id,
            origin.sender_id.and_then(|v| v.parse::<uuid::Uuid>().ok()),
        ) {
            (Some(workspace_id), Some(id)) => state
                .profile_repo
                .name(workspace_id, id)
                .await
                .ok()
                .flatten(),
            (None, Some(id)) => state
                .auth_service
                .repo()
                .find_by_id(id)
                .await
                .ok()
                .flatten()
                .and_then(|u| u.display_name),
            _ => None,
        };
        let channel = match origin.channel_uuid {
            Some(id) => state
                .workspace_service
                .find_channel(id)
                .await
                .ok()
                .flatten()
                .and_then(|c| c.name),
            None => None,
        };
        Self { sender, channel }
    }
}

fn notice(reason: Reason) -> Notice {
    match reason {
        Reason::Mention => Notice {
            activity: Some(NotificationType::Mention),
            kind: "mention",
            email: true,
        },
        Reason::Reply => Notice {
            activity: Some(NotificationType::Reply),
            kind: "reply",
            email: false,
        },
        Reason::Direct => Notice {
            activity: Some(NotificationType::Dm),
            kind: "dm",
            email: true,
        },
        Reason::Keyword => Notice {
            activity: Some(NotificationType::Keyword),
            kind: "keyword",
            email: false,
        },
        Reason::Message => Notice {
            activity: None,
            kind: "message",
            email: false,
        },
    }
}

pub async fn notify_message(
    state: &crate::state::AppState,
    repo: &NotificationRepo,
    push: &PushSender,
    pub_conn: &mut redis::aio::ConnectionManager,
    event_id: uuid::Uuid,
    event_payload: &serde_json::Value,
) -> bool {
    let content = preview_text(event_payload);
    let origin = Origin::of(event_payload, &content);
    let (Some(channel_id), Some(sender), Some(message_id)) = (
        origin.channel_uuid,
        origin.sender_id.and_then(|v| v.parse::<uuid::Uuid>().ok()),
        origin.message_id.and_then(|v| v.parse::<uuid::Uuid>().ok()),
    ) else {
        return true;
    };

    let bot = event_payload.pointer("/metadata/bot");
    let reminder = event_payload
        .pointer("/metadata/calendar")
        .and_then(|v| v.as_str())
        == Some("reminder");
    let author = match bot.and_then(|b| b.get("hook_id")) {
        Some(_) => None,
        None => Some(sender),
    };
    let mut recipients = match repo.recipients(channel_id, author).await {
        Ok(recipients) => recipients,
        Err(e) => {
            warn!(channel_id = %channel_id, "Notification consumer: failed to read recipients: {e}");
            return false;
        }
    };

    let root = origin
        .thread_parent_id
        .and_then(|v| v.parse::<uuid::Uuid>().ok());
    let followers: HashSet<uuid::Uuid> = match root {
        Some(root) => match state.thread_repo.reply_recipients(root, author).await {
            Ok(followers) => followers.into_iter().collect(),
            Err(e) => {
                warn!(root_message_id = %root, "Notification consumer: failed to read thread followers: {e}");
                return false;
            }
        },
        None => HashSet::new(),
    };
    let members: HashSet<uuid::Uuid> = recipients.iter().map(|r| r.user_id).collect();
    recipients.extend(
        followers
            .iter()
            .filter(|uid| !members.contains(uid))
            .map(|&user_id| Recipient {
                user_id,
                level: NotifyLevel::Mentions,
                muted: false,
                direct: false,
            }),
    );

    let mentioned: HashSet<uuid::Uuid> = mentioned_ids(event_payload).into_iter().collect();
    let keywords = match keyword_matches(repo, channel_id, author, event_payload).await {
        Ok(keywords) => keywords,
        Err(e) => {
            warn!(channel_id = %channel_id, "Notification consumer: failed to match keywords: {e}");
            return false;
        }
    };
    let reasons: Vec<(uuid::Uuid, Reason)> = recipients
        .iter()
        .filter_map(|r| {
            let signals = Signals {
                mentioned: mentioned.contains(&r.user_id),
                following: followers.contains(&r.user_id),
                keyword: keywords.contains_key(&r.user_id),
                in_thread: root.is_some() && !origin.in_channel,
            };
            reason_for(r, signals).map(|reason| (r.user_id, reason))
        })
        .collect();
    if reasons.is_empty() {
        return true;
    }

    let mut names = Names::of(state, &origin).await;
    if let Some(name) = bot.and_then(|b| b.get("name")).and_then(|v| v.as_str()) {
        names.sender = Some(name.to_string());
    }
    let reply_origin = Origin {
        message_id: origin.thread_parent_id,
        ..origin
    };
    match state.message_repo.find_by_id(message_id).await {
        Ok(Some(_)) => {}
        Ok(None) => return true,
        Err(e) => {
            warn!(message_id = %message_id, "Notification consumer: failed to check the message is still there: {e}");
            return false;
        }
    }
    let via = Via {
        state,
        repo,
        push,
        event_id,
    };
    let mut reached_everyone = true;
    for (uid, reason) in reasons {
        let at = if reason == Reason::Reply {
            &reply_origin
        } else {
            &origin
        };
        let data = NotificationData {
            keyword: keywords
                .get(&uid)
                .filter(|_| reason == Reason::Keyword)
                .cloned(),
            ..at.data(&names)
        };
        let mut said = notice(reason);
        said.email &= !reminder;
        reached_everyone &= deliver(&via, pub_conn, uid, at, &said, &data).await;
    }
    reached_everyone
}

async fn keyword_matches(
    repo: &NotificationRepo,
    channel_id: uuid::Uuid,
    author: Option<uuid::Uuid>,
    payload: &serde_json::Value,
) -> sqlx::Result<HashMap<uuid::Uuid, String>> {
    let content = crate::messaging::mentions::addressed_text(
        payload
            .get("content")
            .and_then(|v| v.as_str())
            .unwrap_or(""),
        payload.pointer("/metadata/forwarded_from").is_some(),
    );
    if content.trim().is_empty() {
        return Ok(HashMap::new());
    }
    let matches = repo.keyword_matches(channel_id, author, &content).await?;
    Ok(matches
        .into_iter()
        .map(|m| (m.user_id, m.keyword))
        .collect())
}

struct Via<'a> {
    state: &'a crate::state::AppState,
    repo: &'a NotificationRepo,
    push: &'a PushSender,
    event_id: uuid::Uuid,
}

async fn deliver(
    via: &Via<'_>,
    pub_conn: &mut redis::aio::ConnectionManager,
    uid: uuid::Uuid,
    origin: &Origin<'_>,
    notice: &Notice,
    data: &NotificationData,
) -> bool {
    let Via {
        state,
        repo,
        push,
        event_id,
    } = *via;
    let content = origin.content;
    let Some(ws_id) = origin.workspace_id else {
        return true;
    };
    let body = Some(content).filter(|c| !c.is_empty());

    let claimed = repo
        .claim_delivery(event_id, uid, ws_id, notice.activity.as_ref(), body, data)
        .await;
    match claimed {
        Ok(true) => {}
        Ok(false) => return true,
        Err(e) => {
            warn!(
                user_id = %uid,
                workspace_id = %ws_id,
                "Notification consumer: failed to persist a notification: {}",
                e
            );
            return false;
        }
    }

    if repo.is_dnd_active(ws_id, uid).await.unwrap_or(false) {
        return true;
    }

    let notif_event = serde_json::json!({
        "event_type": "notification.push",
        "payload": super::push_event(uid, ws_id, notice.kind, body, data),
    });

    let json = serde_json::to_string(&notif_event).unwrap_or_default();
    let _: Result<(), _> = pub_conn.publish("events:notification", &json).await;

    if notice.email {
        super::email::enqueue(
            state,
            super::email::PendingMention {
                user_id: uid,
                workspace_id: ws_id,
                channel_id: data.channel_id,
                message_id: data.message_id,
                sender_name: data.sender_name.as_deref(),
                channel_name: data.channel_name.as_deref(),
                direct: notice.activity == Some(NotificationType::Dm),
            },
        )
        .await;
    }

    if crate::presence::is_active(pub_conn, uid).await {
        return true;
    }

    let words = words_for(state, uid).await;
    let badge = repo.unread_count_everywhere(uid).await.unwrap_or(0);
    push.send_to_user(
        uid,
        &PushPayload {
            title: super::text::title(&words, notice.kind, data),
            body: PushPayload::preview(&super::text::body(&words, notice.kind, data, content)),
            workspace_id: Some(ws_id.to_string()),
            channel_id: data.channel_id.map(|id| id.to_string()),
            message_id: data.message_id.map(|id| id.to_string()),
            thread_parent_id: data.thread_parent_id.map(|id| id.to_string()),
            badge_count: badge,
        },
    )
    .await;
    true
}

async fn words_for(
    state: &crate::state::AppState,
    user_id: uuid::Uuid,
) -> super::text::Words<'static> {
    let language = state
        .profile_repo
        .preferences(user_id)
        .await
        .ok()
        .flatten()
        .map(|prefs| prefs.language)
        .unwrap_or_default();
    super::text::words(language)
}

/// A ring that reaches the worker late — redelivered after a crash, or read
/// from a backlog — is dropped rather than rung: a call announced a minute
/// after it started is worse than one not announced. A ring delivered twice
/// creates one notification, because the row is unique per person and call.
pub async fn notify_ring(
    state: &crate::state::AppState,
    repo: &NotificationRepo,
    push: &PushSender,
    pub_conn: &mut redis::aio::ConnectionManager,
    event: &Event,
) {
    if chrono::Utc::now() - event.timestamp > RING_MAX_AGE {
        return;
    }

    let field = |name: &str| {
        event
            .payload
            .get(name)
            .and_then(|v| v.as_str())
            .and_then(|v| v.parse::<uuid::Uuid>().ok())
    };
    let (Some(to_user_id), Some(workspace_id), Some(huddle_id)) = (
        field("to_user_id"),
        field("workspace_id"),
        field("huddle_id"),
    ) else {
        return;
    };

    let data = NotificationData {
        huddle_id: Some(huddle_id),
        from_user_id: field("from_user_id"),
        ..Default::default()
    };

    let created = match repo
        .create(
            to_user_id,
            workspace_id,
            &NotificationType::Call,
            None,
            &data,
        )
        .await
    {
        Ok(created) => created,
        Err(e) => {
            warn!(user_id = %to_user_id, "failed to persist call notification: {}", e);
            return;
        }
    };
    if created.is_none() {
        return;
    }

    if repo
        .is_dnd_active(workspace_id, to_user_id)
        .await
        .unwrap_or(false)
    {
        return;
    }

    let notif_event = serde_json::json!({
        "event_type": "notification.push",
        "payload": super::push_event(to_user_id, workspace_id, "call", None, &data),
    });
    let json = serde_json::to_string(&notif_event).unwrap_or_default();
    let _: Result<(), _> = pub_conn.publish("events:notification", &json).await;

    if crate::presence::is_active(pub_conn, to_user_id).await {
        return;
    }
    let words = words_for(state, to_user_id).await;
    let caller = match data.from_user_id {
        Some(from) => state
            .profile_repo
            .name(workspace_id, from)
            .await
            .ok()
            .flatten(),
        None => None,
    }
    .unwrap_or_else(|| words.get("activity.someone", &[]));
    push.ring_user(
        to_user_id,
        &crate::push::relay::PhonePush::ring(
            caller,
            words.get("activity.call", &[]),
            workspace_id,
            huddle_id,
            data.from_user_id,
        ),
    )
    .await;
}

pub async fn notify_list(
    state: &crate::state::AppState,
    repo: &NotificationRepo,
    push: &PushSender,
    pub_conn: &mut redis::aio::ConnectionManager,
    event: &Event,
) -> bool {
    let payload = &event.payload;
    let text = |name: &str| payload.get(name).and_then(|v| v.as_str());
    let uuid = |name: &str| text(name).and_then(|v| v.parse::<uuid::Uuid>().ok());
    let (Some(list_id), Some(item_id)) = (uuid("list_id"), uuid("item_id")) else {
        return true;
    };
    let item_title = text("item_title")
        .filter(|title| !title.trim().is_empty())
        .map(|title| match title {
            title if title.chars().count() > ITEM_TITLE_MAX_CHARS => {
                let clipped: String = title.chars().take(ITEM_TITLE_MAX_CHARS - 1).collect();
                format!("{clipped}…")
            }
            title => title.to_string(),
        });
    let assigned = event.event_type == "list.assigned";
    let (actor, candidates, body) = if assigned {
        (
            text("actor_id"),
            ids_in(payload, "assignee_ids"),
            String::new(),
        )
    } else {
        (
            text("author_id"),
            mentioned_ids(payload),
            payload
                .pointer("/comment/content")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string(),
        )
    };
    let Some(actor_id) = actor.and_then(|v| v.parse::<uuid::Uuid>().ok()) else {
        return true;
    };
    let mut candidates: Vec<uuid::Uuid> = candidates
        .into_iter()
        .filter(|id| *id != actor_id)
        .collect();
    candidates.sort();
    candidates.dedup();
    if candidates.is_empty() {
        return true;
    }

    let readers = match uuid("channel_id") {
        Some(channel_id) => {
            match state
                .list_repo
                .channel_members_among(channel_id, &candidates)
                .await
            {
                Ok(readers) => readers,
                Err(e) => {
                    warn!(list_id = %list_id, "Notification consumer: failed to read list readers: {e}");
                    return false;
                }
            }
        }
        None => uuid("owner_id")
            .filter(|owner| candidates.contains(owner))
            .into_iter()
            .collect(),
    };
    if readers.is_empty() {
        return true;
    }

    let origin = Origin {
        workspace_id: uuid("workspace_id"),
        channel_uuid: uuid("channel_id"),
        message_id: None,
        thread_parent_id: None,
        in_channel: false,
        sender_id: actor,
        content: &body,
        list_item: Some((list_id, item_id)),
    };
    let names = Names::of(state, &origin).await;
    let notice = Notice {
        activity: Some(NotificationType::List),
        kind: "list",
        email: false,
    };
    let data = NotificationData {
        item_title,
        list_title: text("list_title").map(str::to_string),
        assigned,
        ..origin.data(&names)
    };
    let via = Via {
        state,
        repo,
        push,
        event_id: event.id,
    };
    let mut reached_everyone = true;
    for uid in readers {
        reached_everyone &= deliver(&via, pub_conn, uid, &origin, &notice, &data).await;
    }
    reached_everyone
}

fn preview_text(payload: &serde_json::Value) -> String {
    let content = payload
        .get("content")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if !content.is_empty() {
        return content.to_string();
    }
    let metadata = payload.get("metadata").unwrap_or(&serde_json::Value::Null);
    if let Some(gif) = metadata.get("gif") {
        let title = gif
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        return if title.is_empty() {
            "GIF".to_string()
        } else {
            format!("GIF: {title}")
        };
    }
    let files = crate::files::service::attachments_in(metadata);
    match files.as_slice() {
        [] => String::new(),
        [only] => format!("📎 {}", only.filename),
        many => format!("📎 {} files", many.len()),
    }
}
