use uuid::Uuid;

use crate::state::AppState;

pub async fn announce(state: &AppState, user_id: Uuid, workspace_id: Uuid) {
    let payload = serde_json::json!({ "user_id": user_id, "workspace_id": workspace_id });
    if let Err(e) = state.publisher.publish("later.updated", payload).await {
        tracing::warn!("failed to announce a Later change: {e}");
    }
}
