use std::sync::Arc;

use axum::extract::{Path, State};
use axum::Json;
use garde::Validate;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use shared_common::errors::{AppError, AppResult};

use super::executor::{self, Outcome, Trigger};
use super::models::*;
use super::repo::NewScheduledMessage;
use crate::authz;
use crate::dto::{DataList, StatusResponse};
use crate::middleware::AuthUser;
use crate::state::AppState;

pub fn router() -> OpenApiRouter<Arc<AppState>> {
    OpenApiRouter::new()
        .routes(routes!(list_scheduled, create_scheduled))
        .routes(routes!(reschedule, cancel_scheduled))
        .routes(routes!(send_now))
}

async fn require_target_access(
    state: &AppState,
    auth: &AuthUser,
    workspace_id: Uuid,
    channel_id: Uuid,
    content: &str,
) -> AppResult<()> {
    let channel = authz::find_channel(state, channel_id).await?;
    if channel.workspace_id != workspace_id {
        return Err(AppError::Validation(
            "Channel does not belong to this workspace".into(),
        ));
    }
    crate::authz::require_channel_post(state, channel_id, auth.user_id).await?;
    if crate::messaging::mentions::mentions_everyone(content) {
        crate::authz::require_broadcast(state, &channel, auth.user_id).await?;
    }
    Ok(())
}

#[utoipa::path(get, path = "/workspaces/{ws_id}/scheduled-messages", tag = "scheduled", responses((status = 200, body = DataList<ScheduledMessage>)))]
async fn list_scheduled(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Path(ws_id): Path<Uuid>,
) -> AppResult<Json<DataList<ScheduledMessage>>> {
    let messages = state
        .scheduled_repo
        .list_pending_for_user(ws_id, auth.user_id)
        .await?;
    Ok(Json(messages.into()))
}

#[utoipa::path(post, path = "/workspaces/{ws_id}/scheduled-messages", tag = "scheduled", request_body = CreateScheduledMessageRequest, responses((status = 200, body = ScheduledMessage)))]
async fn create_scheduled(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Path(ws_id): Path<Uuid>,
    Json(req): Json<CreateScheduledMessageRequest>,
) -> AppResult<Json<ScheduledMessage>> {
    req.validate()?;
    crate::files::service::check_attachment_ids(&req.attachment_ids)?;
    if req.content.trim().is_empty() && req.attachment_ids.is_empty() {
        return Err(AppError::Validation(
            "Message content cannot be empty".into(),
        ));
    }
    require_target_access(&state, &auth, ws_id, req.channel_id, &req.content).await?;
    let thread_parent_id = match req.thread_parent_id {
        Some(parent_id) => Some(
            crate::messaging::service::thread_root(&state, req.channel_id, parent_id)
                .await?
                .id,
        ),
        None => None,
    };
    hold_attachments(
        &state,
        &mut *state.pool.acquire().await?,
        &req.attachment_ids,
        ws_id,
        auth.user_id,
        attachments_kept_until(req.send_at),
    )
    .await?;

    let scheduled = state
        .scheduled_repo
        .create(NewScheduledMessage {
            workspace_id: ws_id,
            user_id: auth.user_id,
            channel_id: req.channel_id,
            content: &req.content,
            send_at: req.send_at,
            attachment_ids: &req.attachment_ids,
            thread_parent_id,
            also_in_channel: req.also_to_channel && thread_parent_id.is_some(),
        })
        .await?;

    Ok(Json(scheduled))
}

async fn hold_attachments(
    state: &AppState,
    conn: &mut sqlx::PgConnection,
    ids: &[Uuid],
    workspace_id: Uuid,
    user_id: Uuid,
    until: chrono::DateTime<chrono::Utc>,
) -> AppResult<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let held = state
        .file_repo
        .hold_drafts_in(conn, ids, workspace_id, user_id, until)
        .await?;
    if held != ids.len() as u64 {
        return Err(AppError::Validation(
            "Attach only files you uploaded here and have not sent yet".into(),
        ));
    }
    Ok(())
}

async fn owned_open(state: &AppState, id: Uuid, user_id: Uuid) -> AppResult<ScheduledMessage> {
    let scheduled = state
        .scheduled_repo
        .find_by_id(id)
        .await?
        .ok_or_else(|| AppError::NotFound("Scheduled message not found".into()))?;
    if scheduled.user_id != user_id {
        return Err(AppError::Forbidden(
            "Can only manage your own scheduled messages".into(),
        ));
    }
    if scheduled.sent_at.is_some() && scheduled.failure.is_none() {
        return Err(AppError::Conflict(
            "That message has already been sent".into(),
        ));
    }
    if scheduled.canceled_at.is_some() {
        return Err(AppError::Conflict(
            "That message was already canceled".into(),
        ));
    }
    Ok(scheduled)
}

async fn no_longer_open(state: &AppState, seen: &ScheduledMessage) -> AppError {
    match owned_open(state, seen.id, seen.user_id).await {
        Err(e) => e,
        Ok(now) if now.send_at != seen.send_at => {
            AppError::Conflict("That message was moved to another time".into())
        }
        Ok(_) => AppError::Conflict("That message is already on its way".into()),
    }
}

#[utoipa::path(patch, path = "/scheduled-messages/{id}", tag = "scheduled", request_body = RescheduleRequest, responses((status = 200, body = ScheduledMessage)))]
async fn reschedule(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
    Json(req): Json<RescheduleRequest>,
) -> AppResult<Json<ScheduledMessage>> {
    req.validate()?;
    let scheduled = owned_open(&state, id, auth.user_id).await?;
    let mut tx = state.pool.begin().await?;
    let Some(updated) = state
        .scheduled_repo
        .reschedule_in(&mut tx, id, req.send_at)
        .await?
    else {
        drop(tx);
        return Err(no_longer_open(&state, &scheduled).await);
    };
    hold_attachments(
        &state,
        &mut tx,
        &updated.attachment_ids,
        updated.workspace_id,
        auth.user_id,
        attachments_kept_until(req.send_at),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(updated))
}

#[utoipa::path(delete, path = "/scheduled-messages/{id}", tag = "scheduled", responses((status = 200, body = StatusResponse)))]
async fn cancel_scheduled(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<StatusResponse>> {
    let scheduled = owned_open(&state, id, auth.user_id).await?;
    let mut tx = state.pool.begin().await?;
    if !state.scheduled_repo.cancel_in(&mut tx, id).await? {
        drop(tx);
        return Err(no_longer_open(&state, &scheduled).await);
    }
    if !scheduled.attachment_ids.is_empty() {
        state
            .file_repo
            .hold_drafts_in(
                &mut tx,
                &scheduled.attachment_ids,
                scheduled.workspace_id,
                auth.user_id,
                crate::files::service::draft_deadline(),
            )
            .await?;
    }
    tx.commit().await?;
    Ok(Json(StatusResponse::new("canceled")))
}

#[utoipa::path(post, path = "/scheduled-messages/{id}/send", tag = "scheduled", responses((status = 200, body = StatusResponse)))]
async fn send_now(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<StatusResponse>> {
    let scheduled = owned_open(&state, id, auth.user_id).await?;
    match executor::deliver(&state, &scheduled, Trigger::SendNow).await {
        Ok(Outcome::Sent) => Ok(Json(StatusResponse::new("sent"))),
        Ok(Outcome::Superseded) => Err(no_longer_open(&state, &scheduled).await),
        Err(failure) => Err(AppError::Conflict(failure.author_message().into())),
    }
}
