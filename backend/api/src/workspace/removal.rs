use uuid::Uuid;

use shared_common::errors::AppResult;

use crate::state::AppState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Removal {
    Restorable,
    Permanent,
}

pub async fn remove(state: &AppState, workspace_id: Uuid, removal: Removal) -> AppResult<()> {
    let repo = &state.workspace_service.repo;
    let mut tx = state.pool.begin().await?;
    let delete_type = match removal {
        Removal::Permanent => {
            repo.hard_delete_workspace_in(&mut tx, workspace_id).await?;
            "hard"
        }
        Removal::Restorable => {
            repo.soft_delete_workspace_in(&mut tx, workspace_id).await?;
            "soft"
        }
    };
    let staged = state
        .publisher
        .stage_workspace_deleted(&mut tx, workspace_id, delete_type)
        .await?;
    tx.commit().await?;
    state.publisher.dispatch(staged).await;
    Ok(())
}
