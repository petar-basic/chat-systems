use uuid::Uuid;

use super::models::ThreadState;
use crate::state::AppState;

pub async fn announce(state: &AppState, user_id: Uuid, workspace_id: Uuid, thread: &ThreadState) {
    let payload = serde_json::json!({
        "user_id": user_id,
        "workspace_id": workspace_id,
        "root_message_id": thread.root_message_id,
        "following": thread.following,
        "unread_count": thread.unread_count,
    });
    if let Err(e) = state.publisher.publish("thread.read_state", payload).await {
        tracing::warn!(root_message_id = %thread.root_message_id, "failed to announce a thread's read state: {e}");
    }
}

pub async fn announce_reply(state: &AppState, root_message_id: Uuid, workspace_id: Uuid) {
    let followers = match state.thread_repo.follower_states(root_message_id).await {
        Ok(followers) => followers,
        Err(e) => {
            tracing::warn!(%root_message_id, "failed to read a thread's followers: {e}");
            return;
        }
    };
    for follower in followers {
        let thread = ThreadState {
            root_message_id,
            following: follower.following,
            unread_count: follower.unread_count,
        };
        announce(state, follower.user_id, workspace_id, &thread).await;
    }
}
