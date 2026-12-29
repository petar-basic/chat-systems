use uuid::Uuid;

use shared_common::errors::{AppError, AppResult};

use super::models::{gifs_on, GifProvider, GifRating, GifSettings};
use crate::state::AppState;

pub async fn are_on(state: &AppState, ws_id: Uuid) -> AppResult<bool> {
    Ok(available(state, ws_id).await?.is_some())
}

pub async fn require_on(state: &AppState, ws_id: Uuid) -> AppResult<()> {
    if are_on(state, ws_id).await? {
        Ok(())
    } else {
        Err(off())
    }
}

pub(crate) async fn available(state: &AppState, ws_id: Uuid) -> AppResult<Option<GifSettings>> {
    let Some(api_key) = state.instance_settings_repo.giphy_api_key().await? else {
        return Ok(None);
    };
    let workspace = state
        .workspace_service
        .repo
        .find_workspace_by_id(ws_id)
        .await?
        .ok_or_else(|| AppError::NotFound("Workspace not found".into()))?;
    if !gifs_on(&workspace.settings) {
        return Ok(None);
    }
    Ok(Some(GifSettings {
        provider: GifProvider::Giphy,
        api_key,
        rating: GifRating::of(&workspace.settings),
    }))
}

pub(crate) fn off() -> AppError {
    AppError::NotFound("GIFs are off in this workspace".into())
}
