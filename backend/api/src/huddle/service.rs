use redis::AsyncCommands;
use uuid::Uuid;

use shared_common::errors::{AppError, AppResult};

use crate::state::AppState;

pub async fn end(state: &AppState, huddle_id: Uuid) -> AppResult<bool> {
    let Some(session) = state.huddle_repo.end_session(huddle_id).await? else {
        return Ok(false);
    };
    if let (Some(root), Some(ended_at)) = (session.message_id, session.ended_at) {
        let participants = state.huddle_repo.participant_ids(huddle_id).await?;
        let mut tx = state.pool.begin().await?;
        let message = state
            .message_repo
            .end_huddle_in(&mut tx, root, ended_at, &participants)
            .await?;
        let staged = state
            .publisher
            .stage_message_updated(&mut tx, &message, session.workspace_id)
            .await?;
        tx.commit().await?;
        state.publisher.dispatch(staged).await;
    }
    state
        .publisher
        .publish(
            "huddle.ended",
            serde_json::json!({
                "huddle_id": session.id,
                "workspace_id": session.workspace_id,
                "channel_id": session.channel_id,
                "dm_partner_id": session.dm_partner_id,
                "initiator_id": session.initiated_by,
            }),
        )
        .await?;
    Ok(true)
}

pub async fn end_if_empty(state: &AppState, huddle_id: Uuid) -> AppResult<bool> {
    if people_in_the_room(state, huddle_id).await? > 0
        || !state.huddle_repo.is_over(huddle_id).await?
    {
        return Ok(false);
    }
    end(state, huddle_id).await
}

async fn people_in_the_room(state: &AppState, huddle_id: Uuid) -> AppResult<i64> {
    let mut conn = state.redis.clone();
    conn.scard(format!("huddle:{huddle_id}:members"))
        .await
        .map_err(|e| AppError::Internal(format!("Redis SCARD failed: {e}")))
}
