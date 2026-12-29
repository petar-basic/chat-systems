use std::sync::Arc;

use axum::extract::{Multipart, Path, State};
use axum::Json;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use shared_common::errors::{is_unique_violation, AppError, AppResult};

use super::{storage_key, validate_name, MAX_EMOJI_BYTES};
use crate::audit::{self, AuditAction, AuditEntry, ClientIp};
use crate::authz;
use crate::dto::{DataList, StatusResponse};
use crate::middleware::AuthUser;
use crate::state::AppState;
use crate::workspace::models::WorkspaceRole;
const ALLOWED_TYPES: &[&str] = &["image/png", "image/gif", "image/webp", "image/jpeg"];

pub fn router() -> OpenApiRouter<Arc<AppState>> {
    OpenApiRouter::new()
        .routes(routes!(list_emojis, upload_emoji))
        .routes(routes!(delete_emoji))
}

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub struct EmojiView {
    pub id: Uuid,
    pub name: String,
    pub url: String,
    pub created_by: Uuid,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub struct EmojiCreated {
    pub id: Uuid,
    pub name: String,
    pub url: String,
}

#[utoipa::path(get, path = "/workspaces/{ws_id}/emojis", tag = "emoji", responses((status = 200, body = DataList<EmojiView>)))]
async fn list_emojis(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Path(ws_id): Path<Uuid>,
) -> AppResult<Json<DataList<EmojiView>>> {
    authz::require_workspace_member(&state, ws_id, auth.user_id).await?;

    let emojis = state.emoji_repo.list(ws_id).await?;
    let data = emojis
        .into_iter()
        .map(|e| EmojiView {
            url: state.file_storage.public_url(&e.storage_key),
            id: e.id,
            name: e.name,
            created_by: e.created_by,
            created_at: e.created_at,
        })
        .collect();
    Ok(Json(DataList { data }))
}

#[utoipa::path(post, path = "/workspaces/{ws_id}/emojis", tag = "emoji", request_body(content = String, content_type = "multipart/form-data", description = "`name` and an image field of at most 256 KiB"), responses((status = 200, body = EmojiCreated)))]
async fn upload_emoji(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    ip: ClientIp,
    Path(ws_id): Path<Uuid>,
    mut multipart: Multipart,
) -> AppResult<Json<EmojiCreated>> {
    authz::require_workspace_member(&state, ws_id, auth.user_id).await?;

    let mut name: Option<String> = None;
    let mut image: Option<(Vec<u8>, String)> = None;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| AppError::BadRequest(format!("Invalid multipart: {e}")))?
    {
        match field.name().unwrap_or_default() {
            "name" => {
                let raw = field
                    .text()
                    .await
                    .map_err(|e| AppError::BadRequest(format!("Invalid name field: {e}")))?;
                name = Some(validate_name(&raw)?);
            }
            "image" => {
                let content_type = field
                    .content_type()
                    .unwrap_or("application/octet-stream")
                    .to_string();
                if !ALLOWED_TYPES.contains(&content_type.as_str()) {
                    return Err(AppError::Validation(
                        "An emoji is a PNG, GIF, WebP or JPEG image".into(),
                    ));
                }
                let bytes = field
                    .bytes()
                    .await
                    .map_err(|e| AppError::BadRequest(format!("Could not read the image: {e}")))?;
                if bytes.len() as u64 > MAX_EMOJI_BYTES {
                    return Err(AppError::Validation(format!(
                        "An emoji is at most {} KB",
                        MAX_EMOJI_BYTES / 1024
                    )));
                }
                image = Some((bytes.to_vec(), content_type));
            }
            _ => {}
        }
    }

    let name = name.ok_or_else(|| AppError::Validation("An emoji needs a name".into()))?;
    let (bytes, content_type) =
        image.ok_or_else(|| AppError::Validation("An emoji needs an image".into()))?;

    let storage_key = storage_key(ws_id, &content_type);
    state
        .file_storage
        .upload(&storage_key, bytes, &content_type)
        .await?;

    let emoji = match state
        .emoji_repo
        .create(ws_id, &name, &storage_key, auth.user_id)
        .await
    {
        Ok(emoji) => emoji,
        Err(e) => {
            // The object is orphaned otherwise: the row is what anything ever
            // looks the image up by.
            let _ = state.file_storage.delete(&storage_key).await;
            if is_unique_violation(&e) {
                return Err(AppError::Conflict(format!(
                    ":{name}: already exists in this workspace"
                )));
            }
            return Err(e.into());
        }
    };

    announce_change(&state, ws_id).await?;

    audit::record(
        &state,
        AuditEntry::new(AuditAction::EmojiCreated, auth.user_id)
            .workspace(ws_id)
            .resource(emoji.id)
            .ip(&ip)
            .details(serde_json::json!({ "name": name })),
    )
    .await;

    Ok(Json(EmojiCreated {
        url: state.file_storage.public_url(&emoji.storage_key),
        id: emoji.id,
        name: emoji.name,
    }))
}

/// Whoever added it, or a workspace admin. An emoji is shared vocabulary, so
/// removing one is a workspace decision rather than a personal one.
#[utoipa::path(delete, path = "/workspaces/{ws_id}/emojis/{emoji_id}", tag = "emoji", responses((status = 200, body = StatusResponse)))]
async fn delete_emoji(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    ip: ClientIp,
    Path((ws_id, emoji_id)): Path<(Uuid, Uuid)>,
) -> AppResult<Json<StatusResponse>> {
    authz::require_workspace_member(&state, ws_id, auth.user_id).await?;

    let emoji = state
        .emoji_repo
        .find(emoji_id)
        .await?
        .filter(|e| e.workspace_id == ws_id)
        .ok_or_else(|| AppError::NotFound("No such emoji".into()))?;

    if emoji.created_by != auth.user_id {
        authz::require_workspace_role(&state, ws_id, auth.user_id, &WorkspaceRole::Admin).await?;
    }

    state.emoji_repo.delete(emoji.id).await?;
    let _ = state.file_storage.delete(&emoji.storage_key).await;
    announce_change(&state, ws_id).await?;

    audit::record(
        &state,
        AuditEntry::new(AuditAction::EmojiDeleted, auth.user_id)
            .workspace(ws_id)
            .resource(emoji.id)
            .ip(&ip)
            .details(serde_json::json!({ "name": emoji.name })),
    )
    .await;

    Ok(Json(StatusResponse::new("deleted")))
}

async fn announce_change(state: &AppState, ws_id: Uuid) -> AppResult<()> {
    state
        .publisher
        .publish_scoped(
            "workspace.emoji_changed",
            ws_id,
            serde_json::json!({ "workspace_id": ws_id }),
        )
        .await
}
