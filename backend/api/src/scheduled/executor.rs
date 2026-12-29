use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use tracing::{info, warn};
use uuid::Uuid;

use super::models::ScheduledMessage;
use crate::authz;
use crate::messaging::models::NewMessage;
use crate::notifications::models::{NotificationData, NotificationType, SystemNotice};
use crate::state::AppState;
use shared_common::errors::AppError;

const TICK_SECS: u64 = 15;
pub(crate) const RETRY_FOR: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    Due,
    SendNow,
}

impl Trigger {
    fn accepts_failed(self) -> bool {
        self == Self::SendNow
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Sent,
    Superseded,
}

/// Why a scheduled message never went out. The reason reaches the author's client,
/// so it is a stable slug rather than a formatted error — the text of a database
/// message is not something a UI should be translating.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeliveryFailure {
    NotAuthorized,
    AuthorInactive,
    ChannelArchived,
    RecipientLeft,
    WorkspaceUnavailable,
    ThreadGone,
    AttachmentGone,
    Internal(String),
}

impl DeliveryFailure {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::NotAuthorized => "not_authorized",
            Self::AuthorInactive => "author_inactive",
            Self::ChannelArchived => "channel_archived",
            Self::RecipientLeft => "recipient_left",
            Self::WorkspaceUnavailable => "workspace_unavailable",
            Self::ThreadGone => "thread_gone",
            Self::AttachmentGone => "attachment_gone",
            Self::Internal(_) => "internal_error",
        }
    }

    pub fn author_message(&self) -> &'static str {
        match self {
            Self::NotAuthorized => "You no longer have access to the destination.",
            Self::AuthorInactive => "Your account is suspended.",
            Self::ChannelArchived => "The channel has been archived.",
            Self::RecipientLeft => "The person you wrote to has left the workspace.",
            Self::WorkspaceUnavailable => "The workspace is no longer available.",
            Self::ThreadGone => "The thread it replied to is gone.",
            Self::AttachmentGone => "A file attached to it is no longer available.",
            Self::Internal(_) => "The server could not deliver it.",
        }
    }

    fn is_retried(&self, trigger: Trigger) -> bool {
        trigger == Trigger::Due && matches!(self, Self::Internal(_))
    }

    fn tell_the_author(&self, trigger: Trigger) -> bool {
        match self {
            Self::AuthorInactive => false,
            Self::Internal(_) => trigger == Trigger::Due,
            _ => true,
        }
    }
}

impl std::fmt::Display for DeliveryFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Internal(detail) => write!(f, "internal_error: {detail}"),
            other => write!(f, "{}", other.as_str()),
        }
    }
}

fn internal(e: impl std::fmt::Display) -> DeliveryFailure {
    DeliveryFailure::Internal(e.to_string())
}

fn refused(e: AppError, refusal: DeliveryFailure) -> DeliveryFailure {
    match e {
        AppError::Database(_) | AppError::Internal(_) => internal(e),
        _ => refusal,
    }
}

pub async fn start_dispatcher(state: Arc<AppState>) {
    info!("Scheduled message dispatcher started");

    let mut dispatcher = Dispatcher::default();
    loop {
        tokio::time::sleep(Duration::from_secs(TICK_SECS)).await;
        dispatcher.pass(&state, Instant::now()).await;
    }
}

#[derive(Default)]
pub(crate) struct Dispatcher {
    first_failed: HashMap<(Uuid, DateTime<Utc>), Instant>,
}

impl Dispatcher {
    pub(crate) async fn pass(&mut self, state: &AppState, now: Instant) -> usize {
        let first_failed = std::mem::take(&mut self.first_failed);
        let due = match state.scheduled_repo.due().await {
            Ok(due) => due,
            Err(e) => {
                warn!("Failed to list due scheduled messages: {}", e);
                return 0;
            }
        };

        let mut sent = 0;
        for scheduled in &due {
            let failure = match deliver(state, scheduled, Trigger::Due).await {
                Ok(Outcome::Sent) => {
                    sent += 1;
                    continue;
                }
                Ok(Outcome::Superseded) => continue,
                Err(failure) => failure,
            };
            warn!(
                scheduled_id = %scheduled.id,
                "Scheduled message delivery failed: {}", failure
            );
            if !failure.is_retried(Trigger::Due) {
                continue;
            }
            let key = (scheduled.id, scheduled.send_at);
            let since = first_failed.get(&key).copied().unwrap_or(now);
            let given_up = now.duration_since(since) >= RETRY_FOR
                && settle_failure(state, scheduled, Trigger::Due, &failure).await;
            if !given_up {
                self.first_failed.insert(key, since);
            }
        }
        sent
    }
}

pub(crate) async fn deliver(
    state: &AppState,
    scheduled: &ScheduledMessage,
    trigger: Trigger,
) -> Result<Outcome, DeliveryFailure> {
    let result = post(state, scheduled, trigger).await;
    if let Err(failure) = &result {
        if !failure.is_retried(trigger) {
            settle_failure(state, scheduled, trigger, failure).await;
        }
    }
    result
}

async fn settle_failure(
    state: &AppState,
    scheduled: &ScheduledMessage,
    trigger: Trigger,
    failure: &DeliveryFailure,
) -> bool {
    match state
        .scheduled_repo
        .record_failure(scheduled, failure.as_str(), trigger.accepts_failed())
        .await
    {
        Ok(recorded) => {
            if recorded && failure.tell_the_author(trigger) {
                notify_author(state, scheduled, failure).await;
            }
            true
        }
        Err(e) => {
            warn!(
                scheduled_id = %scheduled.id,
                "could not record why a scheduled message failed: {}", e
            );
            false
        }
    }
}

/// The message was authorized when it was scheduled, possibly days ago. Between
/// then and now the author may have left the channel, the workspace or the
/// company, or the channel may have been made announcement-only — so the same
/// predicate the interactive path runs has to run again here, at the moment of
/// the effect.
async fn authorize_channel(
    state: &AppState,
    scheduled: &ScheduledMessage,
) -> Result<(), DeliveryFailure> {
    if authz::still_acting(state, scheduled.workspace_id, scheduled.user_id, None)
        .await
        .map_err(internal)?
        == Some(authz::Stopped::Inactive)
    {
        return Err(DeliveryFailure::AuthorInactive);
    }
    let access = authz::require_channel_access(state, scheduled.channel_id, scheduled.user_id)
        .await
        .map_err(|e| refused(e, DeliveryFailure::NotAuthorized))?;
    match authz::posting_blocked(state, &access)
        .await
        .map_err(internal)?
    {
        Some(authz::PostingBlocked::Archived) => return Err(DeliveryFailure::ChannelArchived),
        Some(authz::PostingBlocked::Departed(_)) => return Err(DeliveryFailure::RecipientLeft),
        Some(authz::PostingBlocked::ModeratorsOnly) => return Err(DeliveryFailure::NotAuthorized),
        None => {}
    }

    let workspace = state
        .workspace_service
        .repo
        .find_workspace_by_id(access.channel.workspace_id)
        .await
        .map_err(internal)?;
    match workspace {
        Some(ws) if ws.is_active => Ok(()),
        _ => Err(DeliveryFailure::WorkspaceUnavailable),
    }
}

async fn post(
    state: &AppState,
    scheduled: &ScheduledMessage,
    trigger: Trigger,
) -> Result<Outcome, DeliveryFailure> {
    authorize_channel(state, scheduled).await?;
    let root = match scheduled.thread_parent_id {
        Some(parent_id) => Some(
            crate::messaging::service::thread_root(state, scheduled.channel_id, parent_id)
                .await
                .map_err(|e| refused(e, DeliveryFailure::ThreadGone))?,
        ),
        None => None,
    };

    let mentioned = crate::messaging::mentions::expand_mentions(
        state,
        scheduled.channel_id,
        scheduled.user_id,
        &scheduled.content,
    )
    .await;

    let mut tx = state.pool.begin().await.map_err(internal)?;
    let completed = state
        .scheduled_repo
        .complete_in(&mut tx, scheduled, trigger.accepts_failed())
        .await
        .map_err(internal)?;
    if !completed {
        tx.rollback().await.map_err(internal)?;
        return Ok(Outcome::Superseded);
    }
    let message = state
        .message_repo
        .create_message_in(
            &mut tx,
            NewMessage {
                channel_id: scheduled.channel_id,
                user_id: scheduled.user_id,
                content: &scheduled.content,
                thread_parent_id: root.as_ref().map(|root| root.id),
                also_in_channel: scheduled.also_in_channel,
                forwarded_from: None,
                gif: None,
                client_message_id: None,
                mentioned: &mentioned,
            },
        )
        .await
        .map_err(internal)?;
    let message = crate::messaging::service::attach_in(
        state,
        &mut tx,
        message,
        &scheduled.attachment_ids,
        &[],
        scheduled.workspace_id,
        scheduled.user_id,
    )
    .await
    .map_err(|e| refused(e, DeliveryFailure::AttachmentGone))?;
    if let Some(root) = &root {
        state
            .thread_repo
            .follow_on_reply_in(
                &mut tx,
                crate::threads::repo::ReplyFollows {
                    root_message_id: root.id,
                    workspace_id: scheduled.workspace_id,
                    replier_id: scheduled.user_id,
                    root_author_id: root.user_id,
                    mentioned: &mentioned,
                    replied_at: message.created_at,
                },
            )
            .await
            .map_err(internal)?;
    }
    let staged = state
        .publisher
        .stage_message_created(&mut tx, &message, scheduled.workspace_id, &mentioned)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;

    state.publisher.dispatch(staged).await;
    if let Some(root) = &root {
        crate::threads::publisher::announce_reply(state, root.id, scheduled.workspace_id).await;
    }

    Ok(Outcome::Sent)
}

/// A message that silently evaporates is worse than one that fails loudly. The
/// author wrote it and expects it to exist somewhere.
async fn notify_author(state: &AppState, scheduled: &ScheduledMessage, failure: &DeliveryFailure) {
    let data = NotificationData {
        notice: Some(SystemNotice::NotDelivered),
        scheduled_message_id: Some(scheduled.id),
        channel_id: Some(scheduled.channel_id),
        failure: Some(failure.as_str().to_string()),
        ..Default::default()
    };

    let result = state
        .notification_repo
        .create(
            scheduled.user_id,
            scheduled.workspace_id,
            &NotificationType::System,
            None,
            &data,
        )
        .await;

    if let Err(e) = result {
        warn!(
            scheduled_id = %scheduled.id,
            "could not tell the author their scheduled message failed: {}", e
        );
    }

    let event = crate::notifications::push_event(
        scheduled.user_id,
        scheduled.workspace_id,
        "system",
        None,
        &data,
    );
    let _ = state.publisher.publish("notification.push", event).await;
}
