use std::sync::Arc;

use axum::extract::{Path, State};
use axum::Json;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use shared_common::errors::AppResult;

use super::models::GifSettings;
use super::service;
use crate::authz;
use crate::middleware::AuthUser;
use crate::state::AppState;

pub fn router() -> OpenApiRouter<Arc<AppState>> {
    OpenApiRouter::new().routes(routes!(gif_settings))
}

#[utoipa::path(get, path = "/workspaces/{ws_id}/gifs", tag = "messages", responses((status = 200, body = GifSettings)))]
async fn gif_settings(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Path(ws_id): Path<Uuid>,
) -> AppResult<Json<GifSettings>> {
    authz::require_workspace_member(&state, ws_id, auth.user_id).await?;
    service::available(&state, ws_id)
        .await?
        .map(Json)
        .ok_or_else(service::off)
}
