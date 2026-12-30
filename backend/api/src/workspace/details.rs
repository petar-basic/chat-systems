use serde_json::json;
use uuid::Uuid;

use shared_common::errors::{AppError, AppResult};

use super::models::{Channel, PostPolicy};
use crate::audit::{self, AuditAction, AuditEntry, ClientIp};
use crate::messaging::posting::{self, Kind, Post};
use crate::messaging::publisher::EventPublisher;
use crate::state::AppState;

#[derive(Default)]
pub struct Details<'a> {
    pub name: Option<&'a str>,
    pub topic: Option<&'a str>,
    pub description: Option<&'a str>,
    pub post_policy: Option<PostPolicy>,
    pub allow_broadcast_mentions: Option<bool>,
}

impl Details<'_> {
    fn touches_about(&self) -> bool {
        self.name.is_some() || self.topic.is_some() || self.description.is_some()
    }
}

pub async fn update(
    state: &AppState,
    channel: &Channel,
    actor: Uuid,
    ip: &ClientIp,
    details: Details<'_>,
) -> AppResult<Channel> {
    let repo = &state.workspace_service.repo;
    let mut tx = state.pool.begin().await?;
    let mut updated = channel.clone();
    if details.touches_about() {
        updated = repo
            .update_channel(
                &mut tx,
                channel.id,
                details.name,
                details.topic,
                details.description,
            )
            .await
            .map_err(duplicate_channel_name)?;
    }
    if let Some(policy) = details.post_policy {
        updated = repo
            .merge_channel_settings(
                &mut tx,
                channel.id,
                &json!({ "post_policy": policy.as_str() }),
            )
            .await?;
    }
    if let Some(allowed) = details.allow_broadcast_mentions {
        updated = repo
            .merge_channel_settings(
                &mut tx,
                channel.id,
                &json!({ "allow_broadcast_mentions": allowed }),
            )
            .await?;
    }

    let mut posted = Vec::new();
    for (text, metadata) in announcements(channel, &updated) {
        let (_, effects) = posting::post_in(
            state,
            &mut tx,
            Post {
                workspace_id: channel.workspace_id,
                channel_id: channel.id,
                author_id: actor,
                content: &text,
                root: None,
                mentioned: &[],
                kind: Kind::System { metadata },
            },
        )
        .await?;
        posted.push(effects);
    }
    let updated_event = EventPublisher::stage_channel_updated(&mut tx, &updated).await?;
    tx.commit().await?;
    for effects in posted {
        effects.dispatch(state).await;
    }
    state.publisher.dispatch(updated_event).await;

    let entry = |action| {
        AuditEntry::new(action, actor)
            .workspace(channel.workspace_id)
            .resource(channel.id)
            .ip(ip)
    };
    if details.touches_about() {
        audit::record(
            state,
            entry(AuditAction::ChannelUpdated)
                .details(json!({ "from": channel.name, "to": updated.name })),
        )
        .await;
    }
    if let Some(policy) = details.post_policy {
        audit::record(
            state,
            entry(AuditAction::ChannelPostPolicyChanged).details(json!({
                "from": post_policy(channel),
                "to": policy.as_str(),
            })),
        )
        .await;
    }
    if let Some(allowed) = details.allow_broadcast_mentions {
        audit::record(
            state,
            entry(AuditAction::ChannelBroadcastMentionsChanged)
                .details(json!({ "allowed": allowed })),
        )
        .await;
    }

    Ok(updated)
}

pub(crate) async fn announce_created(
    state: &AppState,
    channel: &Channel,
    actor: Uuid,
    ip: &ClientIp,
) -> AppResult<()> {
    state
        .publisher
        .publish_scoped(
            "channel.created",
            channel.workspace_id,
            serde_json::json!({
                "channel_id": channel.id,
                "workspace_id": channel.workspace_id,
                "name": channel.name,
                "channel_type": channel.channel_type,
                "created_by": actor,
            }),
        )
        .await?;

    audit::record(
        state,
        AuditEntry::new(AuditAction::ChannelCreated, actor)
            .workspace(channel.workspace_id)
            .resource(channel.id)
            .ip(ip)
            .details(serde_json::json!({
                "name": channel.name,
                "channel_type": channel.channel_type,
            })),
    )
    .await;
    Ok(())
}

pub(crate) async fn set_archived(
    state: &AppState,
    channel: &Channel,
    user_id: Uuid,
    ip: &ClientIp,
    archived: bool,
) -> AppResult<()> {
    let mut tx = state.pool.begin().await?;
    if !state
        .workspace_service
        .repo
        .set_archived(&mut tx, channel.id, archived)
        .await?
    {
        return Ok(());
    }
    let (text, kind) = if archived {
        ("archived this channel", "channel_archived")
    } else {
        ("unarchived this channel", "channel_unarchived")
    };
    let (_, posted) = posting::post_in(
        state,
        &mut tx,
        Post {
            workspace_id: channel.workspace_id,
            channel_id: channel.id,
            author_id: user_id,
            content: text,
            root: None,
            mentioned: &[],
            kind: Kind::System {
                metadata: serde_json::json!({ "kind": kind }),
            },
        },
    )
    .await?;
    let updated = EventPublisher::stage_channel_updated(
        &mut tx,
        &Channel {
            is_archived: archived,
            ..channel.clone()
        },
    )
    .await?;
    tx.commit().await?;
    posted.dispatch(state).await;
    state.publisher.dispatch(updated).await;

    let action = if archived {
        AuditAction::ChannelArchived
    } else {
        AuditAction::ChannelUnarchived
    };
    audit::record(
        state,
        AuditEntry::new(action, user_id)
            .workspace(channel.workspace_id)
            .resource(channel.id)
            .ip(ip)
            .details(serde_json::json!({ "name": channel.name })),
    )
    .await;
    Ok(())
}

fn post_policy(channel: &Channel) -> &str {
    channel
        .settings
        .get("post_policy")
        .and_then(|v| v.as_str())
        .unwrap_or("everyone")
}

fn announcements(before: &Channel, after: &Channel) -> Vec<(String, serde_json::Value)> {
    let mut said = Vec::new();
    if let (Some(from), Some(to)) = (&before.name, &after.name) {
        if from != to {
            said.push((
                format!("renamed the channel from “{from}” to “{to}”"),
                json!({ "kind": "channel_renamed", "from": from, "to": to }),
            ));
        }
    }
    if let Some(topic) = changed(before.topic.as_deref(), after.topic.as_deref()) {
        said.push((
            match topic {
                Some(topic) => format!("set the channel topic: {topic}"),
                None => "cleared the channel topic".into(),
            },
            json!({ "kind": "channel_topic_changed", "topic": topic }),
        ));
    }
    if let Some(description) = changed(before.description.as_deref(), after.description.as_deref())
    {
        said.push((
            match description {
                Some(description) => format!("set the channel description: {description}"),
                None => "cleared the channel description".into(),
            },
            json!({ "kind": "channel_description_changed", "description": description }),
        ));
    }
    said
}

fn changed<'a>(before: Option<&str>, after: Option<&'a str>) -> Option<Option<&'a str>> {
    let filled = |text: &str| !text.trim().is_empty();
    let after = after.filter(|text| filled(text));
    (before.filter(|text| filled(text)) != after).then_some(after)
}

pub fn duplicate_channel_name(err: sqlx::Error) -> AppError {
    if shared_common::errors::is_unique_violation(&err) {
        AppError::Conflict("A channel with that name already exists".into())
    } else {
        err.into()
    }
}
