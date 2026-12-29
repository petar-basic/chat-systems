use std::sync::Arc;

use axum::extract::{Path, State};
use axum::Json;
use garde::Validate;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use shared_common::errors::{AppError, AppResult};

use super::convert;
use super::models::*;
use super::service::{open, open_direct, require_reachable};
use crate::audit::ClientIp;
use crate::authz;
use crate::bots::{models::Scope, Caller};
use crate::dto::DataList;
use crate::middleware::AuthUser;
use crate::state::AppState;
use crate::workspace::models::Channel;

pub const MAX_GROUP_PARTICIPANTS: usize = 9;

pub fn router() -> OpenApiRouter<Arc<AppState>> {
    OpenApiRouter::new()
        .routes(routes!(list_conversations, create_conversation))
        .routes(routes!(convert_conversation))
}

#[utoipa::path(get, path = "/workspaces/{ws_id}/conversations", tag = "conversations", responses((status = 200, body = DataList<ConversationSummary>)))]
async fn list_conversations(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Path(ws_id): Path<Uuid>,
) -> AppResult<Json<DataList<ConversationSummary>>> {
    authz::require_workspace_member(&state, ws_id, auth.user_id).await?;
    let conversations = state
        .conversation_repo
        .list_for_user(ws_id, auth.user_id)
        .await?;
    Ok(Json(conversations.into()))
}

#[utoipa::path(post, path = "/workspaces/{ws_id}/conversations", tags = ["conversations", "bot"], request_body = CreateConversationRequest, security(("bearer" = []), ("bot" = ["im:write"])), responses((status = 200, body = Conversation)))]
async fn create_conversation(
    State(state): State<Arc<AppState>>,
    caller: Caller,
    Path(ws_id): Path<Uuid>,
    Json(req): Json<CreateConversationRequest>,
) -> AppResult<Json<Conversation>> {
    let auth = caller.scoped(Scope::ImWrite)?;
    let mut participants: Vec<Uuid> = req
        .participant_ids
        .into_iter()
        .filter(|id| *id != auth.user_id)
        .collect();
    participants.sort();
    participants.dedup();

    if participants.is_empty() {
        return Err(AppError::Validation(
            "A conversation needs at least one other participant".into(),
        ));
    }
    if participants.len() + 1 > MAX_GROUP_PARTICIPANTS {
        return Err(AppError::Validation(format!(
            "A conversation holds at most {MAX_GROUP_PARTICIPANTS} people"
        )));
    }
    let starter = authz::require_workspace_member(&state, ws_id, auth.user_id).await?;
    for participant in &participants {
        require_reachable(&state, &starter, *participant).await?;
    }

    if participants.len() == 1 {
        return Ok(Json(
            open_direct(&state, ws_id, auth.user_id, participants[0]).await?,
        ));
    }

    let mut everyone = participants.clone();
    everyone.push(auth.user_id);
    if let Some(existing) = state.conversation_repo.find_group(ws_id, &everyone).await? {
        return Ok(Json(existing));
    }
    Ok(Json(
        open(
            &state,
            ws_id,
            ConversationKind::Group,
            auth.user_id,
            &everyone,
        )
        .await?,
    ))
}

#[utoipa::path(post, path = "/conversations/{conversation_id}/convert", tag = "conversations", request_body = ConvertConversationRequest, responses((status = 200, body = Channel)))]
async fn convert_conversation(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    ip: ClientIp,
    Path(conversation_id): Path<Uuid>,
    Json(req): Json<ConvertConversationRequest>,
) -> AppResult<Json<Channel>> {
    req.validate()?;
    let convertible = convert::require_convertible(&state, conversation_id, auth.user_id).await?;
    Ok(Json(
        convert::convert(&state, &convertible, auth.user_id, &ip, &req.name).await?,
    ))
}
