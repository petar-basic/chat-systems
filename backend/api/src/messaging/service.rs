use uuid::Uuid;

use shared_common::errors::{AppError, AppResult};

use super::models::Message;
use crate::files::service as files;
use crate::state::AppState;

/// Threads are one level deep and stay in their channel: replying to a reply
/// joins the root's thread, and a parent from elsewhere is refused rather than
/// letting a message hang off something its readers cannot see.
pub(crate) async fn thread_root(
    state: &AppState,
    channel_id: Uuid,
    parent_id: Uuid,
) -> AppResult<Message> {
    let gone = || AppError::NotFound("This thread was deleted".into());
    let parent = state
        .message_repo
        .find_root(parent_id)
        .await?
        .ok_or_else(gone)?;
    if parent.channel_id != channel_id {
        return Err(AppError::Validation(
            "Thread parent is not in this channel".into(),
        ));
    }
    match parent.thread_parent_id {
        Some(root_id) => state
            .message_repo
            .find_root(root_id)
            .await?
            .ok_or_else(gone),
        None => Ok(parent),
    }
}

pub(crate) async fn attach_in(
    state: &AppState,
    conn: &mut sqlx::PgConnection,
    msg: Message,
    attachment_ids: &[Uuid],
    copied: &[files::CopiedObject],
    workspace_id: Uuid,
    user_id: Uuid,
) -> AppResult<Message> {
    let mut records =
        files::claim_drafts_in(state, conn, attachment_ids, msg.id, workspace_id, user_id).await?;
    records
        .extend(files::record_copies_in(state, conn, copied, msg.id, workspace_id, user_id).await?);
    if records.is_empty() {
        return Ok(msg);
    }
    Ok(state
        .message_repo
        .set_attachments_in(conn, msg.id, &files::attachments_json(state, &records)?)
        .await?)
}

pub async fn remove_message(
    state: &AppState,
    existing: &Message,
    workspace_id: Uuid,
) -> AppResult<()> {
    if let Err(e) = state
        .message_repo
        .drop_unread_for_message(existing.channel_id, existing.id, existing.user_id)
        .await
    {
        tracing::warn!(
            "failed to adjust unread counts for a deleted message: {}",
            e
        );
    }
    let mut tx = state.pool.begin().await?;
    let parent = state
        .message_repo
        .soft_delete_message_in(&mut tx, existing.id)
        .await?;
    let staged = state
        .publisher
        .stage_message_deleted(&mut tx, existing, workspace_id)
        .await?;
    let parent_staged = match &parent {
        Some(parent) => Some(
            state
                .publisher
                .stage_message_updated(&mut tx, parent, workspace_id)
                .await?,
        ),
        None => None,
    };
    tx.commit().await?;

    files::delete_for_channel_message(state, existing.id).await;
    state.publisher.dispatch(staged).await;
    if let Some(staged) = parent_staged {
        state.publisher.dispatch(staged).await;
    }
    Ok(())
}
