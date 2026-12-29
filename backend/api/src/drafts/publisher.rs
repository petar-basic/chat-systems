use uuid::Uuid;

use super::models::Draft;
use crate::state::AppState;

pub async fn announce(state: &AppState, user_id: Uuid, draft: &Draft) {
    let payload = serde_json::json!({
        "user_id": user_id,
        "workspace_id": draft.workspace_id,
        "draft": draft,
    });
    if let Err(e) = state.publisher.publish("draft.updated", payload).await {
        tracing::warn!("failed to announce a draft change: {e}");
    }
}
