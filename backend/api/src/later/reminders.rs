use std::sync::Arc;

use tracing::{info, warn};

use shared_common::errors::{AppError, AppResult};

use super::models::DueReminder;
use crate::messaging::publisher::EventPublisher;
use crate::notifications::models::NotificationData;
use crate::state::AppState;

const CHECK_EVERY: std::time::Duration = std::time::Duration::from_secs(30);
const SYNC_DUE_EVERY: u32 = 20;

/// A reminder names a channel, and the target may have lost access to it since
/// it was written. Delivering it anyway leaks the channel's existence and, with
/// a message link, a route into a conversation they can no longer read.
pub async fn is_deliverable(state: &AppState, reminder: &DueReminder) -> AppResult<bool> {
    let Some(channel_id) = reminder.channel_id else {
        return Ok(true);
    };
    match crate::authz::require_channel_access(state, channel_id, reminder.user_id).await {
        Ok(_) => Ok(true),
        Err(e @ (AppError::Database(_) | AppError::Internal(_))) => Err(e),
        Err(_) => Ok(false),
    }
}

pub async fn start_checker(state: Arc<AppState>) {
    info!("Reminder checker started");
    let mut tick: u32 = 0;
    loop {
        if tick.is_multiple_of(SYNC_DUE_EVERY) {
            sync_list_due(&state, None).await;
        }
        tick = tick.wrapping_add(1);
        tokio::time::sleep(CHECK_EVERY).await;
        remind_due(&state).await;
        let closed = crate::polls::service::close_due(&state).await;
        if closed > 0 {
            info!(closed, "Closed polls that reached their closing time");
        }
    }
}

pub async fn sync_list_due(state: &AppState, only_list: Option<uuid::Uuid>) {
    match state.later_repo.sync_list_due(only_list).await {
        Ok(changed) => {
            for audience in changed {
                super::publisher::announce(state, audience.user_id, audience.workspace_id).await;
            }
        }
        Err(e) => warn!("Failed to sync list due dates into Later: {e}"),
    }
}

pub async fn remind_due(state: &AppState) -> usize {
    let due = match state.later_repo.due().await {
        Ok(due) => due,
        Err(e) => {
            warn!("Failed to list due reminders: {e}");
            return 0;
        }
    };
    let mut reminded = 0;
    for reminder in due {
        match deliver(state, &reminder).await {
            Ok(true) => reminded += 1,
            Ok(false) => {}
            Err(e) => {
                warn!(reminder_id = %reminder.id, "reminder stays due, it could not be sent: {e}");
            }
        }
    }
    reminded
}

async fn deliver(state: &AppState, reminder: &DueReminder) -> AppResult<bool> {
    let deliverable = is_deliverable(state, reminder).await?;
    let mut tx = state.pool.begin().await?;
    if !state.later_repo.mark_reminded_in(&mut tx, reminder).await? {
        return Ok(false);
    }
    if !deliverable {
        tx.commit().await?;
        warn!(
            reminder_id = %reminder.id,
            "reminder dropped: the target no longer has access to the channel"
        );
        return Ok(false);
    }
    let data = NotificationData {
        channel_id: reminder.channel_id,
        message_id: reminder.message_id,
        later_id: Some(reminder.id),
        ..Default::default()
    };
    let event = crate::notifications::push_event(
        reminder.user_id,
        reminder.workspace_id,
        "reminder",
        reminder.text.as_deref(),
        &data,
    );
    let staged =
        EventPublisher::stage(&mut tx, "notification.push", reminder.workspace_id, event).await?;
    tx.commit().await?;
    state.publisher.dispatch(staged).await;
    super::publisher::announce(state, reminder.user_id, reminder.workspace_id).await;
    Ok(true)
}
