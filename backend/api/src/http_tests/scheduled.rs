use axum::http::StatusCode;
use chrono::{DateTime, Duration, Utc};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use std::time::{Duration as StdDuration, Instant};

use super::common::*;
use crate::scheduled::executor::{
    deliver, DeliveryFailure, Dispatcher, Outcome, Trigger, RETRY_FOR,
};
use crate::scheduled::models::ScheduledMessage;
use crate::state::AppState;

fn in_an_hour() -> String {
    (Utc::now() + Duration::hours(1)).to_rfc3339()
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_member_schedules_into_a_channel_they_can_post_to(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "sched-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Scheduled WS").await;
    let ch_id = seed_channel(&state, ws_id, owner_id, "main", false).await;

    let (status, created) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/scheduled-messages"),
        Some(&owner_token),
        Some(json!({ "channel_id": ch_id, "content": "morning, all", "send_at": in_an_hour() })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "schedule: {created:?}");
    assert!(created["sent_at"].is_null());

    let (status, listing) = send(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{ws_id}/scheduled-messages"),
        Some(&owner_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(listing["data"].as_array().expect("array").len(), 1);

    let (_, messages) = send(
        &app,
        "GET",
        &format!("/api/v1/channels/{ch_id}/messages"),
        Some(&owner_token),
        None,
    )
    .await;
    assert!(
        messages["data"].as_array().expect("array").is_empty(),
        "nothing lands in the channel before its time"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn scheduling_needs_access_to_the_target(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "sched-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Scheduled Guard WS").await;
    let private_id = seed_channel(&state, ws_id, owner_id, "secret", true).await;

    let (outsider_id, _, outsider_token) =
        seed_and_login(&app, &state, "sched-outsider", false).await;
    add_ws_member(&state, ws_id, outsider_id, "member").await;

    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/scheduled-messages"),
        Some(&outsider_token),
        Some(
            json!({ "channel_id": private_id, "content": "sneaking in", "send_at": in_an_hour() }),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "cannot schedule into a private channel you are not in"
    );

    let (_, conv) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/conversations"),
        Some(&owner_token),
        Some(json!({ "participant_ids": [outsider_id] })),
    )
    .await;
    let conv_id = conv["id"].as_str().expect("id");

    let (stranger_id, _, stranger_token) =
        seed_and_login(&app, &state, "sched-stranger", false).await;
    add_ws_member(&state, ws_id, stranger_id, "member").await;
    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/scheduled-messages"),
        Some(&stranger_token),
        Some(json!({ "channel_id": conv_id, "content": "not my thread", "send_at": in_an_hour() })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/scheduled-messages"),
        Some(&owner_token),
        Some(json!({ "content": "no target", "send_at": in_an_hour() })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "needs one target");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn the_scheduled_time_has_to_be_ahead_and_within_reach(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "sched-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Scheduled Time WS").await;
    let ch_id = seed_channel(&state, ws_id, owner_id, "main", false).await;

    for send_at in [
        (Utc::now() - Duration::minutes(1)).to_rfc3339(),
        (Utc::now() + Duration::days(400)).to_rfc3339(),
    ] {
        let (status, _) = send(
            &app,
            "POST",
            &format!("/api/v1/workspaces/{ws_id}/scheduled-messages"),
            Some(&owner_token),
            Some(json!({ "channel_id": ch_id, "content": "when?", "send_at": send_at })),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }

    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/scheduled-messages"),
        Some(&owner_token),
        Some(json!({ "channel_id": ch_id, "content": "   ", "send_at": in_an_hour() })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "empty content");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn only_the_author_reschedules_or_cancels(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "sched-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Scheduled Owner WS").await;
    let ch_id = seed_channel(&state, ws_id, owner_id, "main", false).await;
    let (other_id, _, other_token) = seed_and_login(&app, &state, "sched-other", false).await;
    add_ws_member(&state, ws_id, other_id, "member").await;

    let (_, created) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/scheduled-messages"),
        Some(&owner_token),
        Some(json!({ "channel_id": ch_id, "content": "later", "send_at": in_an_hour() })),
    )
    .await;
    let id = created["id"].as_str().expect("id").to_string();

    let (status, _) = send(
        &app,
        "PATCH",
        &format!("/api/v1/scheduled-messages/{id}"),
        Some(&other_token),
        Some(json!({ "send_at": in_an_hour() })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let later = (Utc::now() + Duration::hours(5)).to_rfc3339();
    let (status, moved) = send(
        &app,
        "PATCH",
        &format!("/api/v1/scheduled-messages/{id}"),
        Some(&owner_token),
        Some(json!({ "send_at": later })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "author reschedules: {moved:?}");

    let (status, _) = send(
        &app,
        "DELETE",
        &format!("/api/v1/scheduled-messages/{id}"),
        Some(&other_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _) = send(
        &app,
        "DELETE",
        &format!("/api/v1/scheduled-messages/{id}"),
        Some(&owner_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _) = send(
        &app,
        "DELETE",
        &format!("/api/v1/scheduled-messages/{id}"),
        Some(&owner_token),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "a canceled message cannot be canceled twice"
    );

    let (_, listing) = send(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{ws_id}/scheduled-messages"),
        Some(&owner_token),
        None,
    )
    .await;
    assert!(
        listing["data"].as_array().expect("array").is_empty(),
        "canceled messages drop off the pending list"
    );

    let unknown = Uuid::new_v4();
    let (status, _) = send(
        &app,
        "DELETE",
        &format!("/api/v1/scheduled-messages/{unknown}"),
        Some(&owner_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn the_dispatcher_delivers_due_messages_exactly_once(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "sched-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Dispatch WS").await;
    let ch_id = seed_channel(&state, ws_id, owner_id, "main", false).await;
    let (partner_id, _, partner_token) = seed_and_login(&app, &state, "sched-partner", false).await;
    add_ws_member(&state, ws_id, partner_id, "member").await;

    let (_, conv) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/conversations"),
        Some(&owner_token),
        Some(json!({ "participant_ids": [partner_id] })),
    )
    .await;
    let conv_id: Uuid = conv["id"].as_str().expect("id").parse().expect("uuid");

    let mut queued = Vec::new();
    for channel in [ch_id, conv_id] {
        let row = state
            .scheduled_repo
            .create(crate::scheduled::repo::NewScheduledMessage {
                workspace_id: ws_id,
                user_id: owner_id,
                channel_id: channel,
                content: "sent by the dispatcher",
                send_at: Utc::now() - Duration::seconds(5),
                attachment_ids: &[],
                thread_parent_id: None,
                also_in_channel: false,
            })
            .await
            .expect("queue a due message");
        queued.push(row);
    }

    assert_eq!(dispatch_due(&state).await, 2, "both due messages go out");
    assert_eq!(
        dispatch_due(&state).await,
        0,
        "a second dispatcher tick delivers nothing"
    );
    for row in &queued {
        assert_eq!(channel_message_count(&state, row.channel_id).await, 1);
        assert_eq!(created_events(&state, row.channel_id).await, 1);
        let after = stored(&state, row.id).await;
        assert!(after.sent_at.is_some());
        assert_eq!(after.failure, None);
    }

    let (_, channel_messages) = send(
        &app,
        "GET",
        &format!("/api/v1/channels/{ch_id}/messages"),
        Some(&owner_token),
        None,
    )
    .await;
    assert_eq!(
        channel_messages["data"][0]["content"],
        "sent by the dispatcher"
    );

    let (_, conversation_messages) = send(
        &app,
        "GET",
        &format!("/api/v1/channels/{conv_id}/messages"),
        Some(&partner_token),
        None,
    )
    .await;
    assert_eq!(
        conversation_messages["data"][0]["content"], "sent by the dispatcher",
        "the partner sees the delivered message"
    );
}

async fn queue(
    state: &AppState,
    ws_id: Uuid,
    user_id: Uuid,
    channel_id: Uuid,
    send_at: DateTime<Utc>,
    attachment_ids: &[Uuid],
) -> ScheduledMessage {
    state
        .scheduled_repo
        .create(crate::scheduled::repo::NewScheduledMessage {
            workspace_id: ws_id,
            user_id,
            channel_id,
            content: "written before losing access",
            send_at,
            attachment_ids,
            thread_parent_id: None,
            also_in_channel: false,
        })
        .await
        .expect("queue a message")
}

async fn queue_due(
    state: &AppState,
    ws_id: Uuid,
    user_id: Uuid,
    channel_id: Uuid,
) -> ScheduledMessage {
    let send_at = Utc::now() - Duration::seconds(5);
    queue(state, ws_id, user_id, channel_id, send_at, &[]).await
}

async fn deliver_due(
    state: &AppState,
    scheduled: &ScheduledMessage,
) -> Result<Outcome, DeliveryFailure> {
    deliver(state, scheduled, Trigger::Due).await
}

async fn stored(state: &AppState, id: Uuid) -> ScheduledMessage {
    state
        .scheduled_repo
        .find_by_id(id)
        .await
        .expect("find")
        .expect("row")
}

async fn created_events(state: &AppState, ch_id: Uuid) -> i64 {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM event_outbox \
          WHERE event_type = 'message.created' AND payload->>'channel_id' = $1",
    )
    .bind(ch_id.to_string())
    .fetch_one(&state.pool)
    .await
    .expect("count events")
}

async fn not_delivered_notices(state: &AppState, user_id: Uuid, ws_id: Uuid) -> usize {
    state
        .notification_repo
        .list_for_user(user_id, ws_id, 50, 0)
        .await
        .expect("list notifications")
        .iter()
        .filter(|n| n.data.notice == Some(crate::notifications::models::SystemNotice::NotDelivered))
        .count()
}

async fn set_archived(state: &AppState, ch_id: Uuid, archived: bool) {
    state
        .workspace_service
        .repo()
        .set_archived(
            &mut state.pool.acquire().await.expect("conn"),
            ch_id,
            archived,
        )
        .await
        .expect("archive");
}

async fn break_posting(state: &AppState) {
    rename_table(
        state,
        "ALTER TABLE event_outbox RENAME TO event_outbox_away",
    )
    .await;
}

async fn repair_posting(state: &AppState) {
    rename_table(
        state,
        "ALTER TABLE event_outbox_away RENAME TO event_outbox",
    )
    .await;
}

async fn rename_table(state: &AppState, sql: &'static str) {
    sqlx::query(sql)
        .execute(&state.pool)
        .await
        .expect("rename table");
}

struct Request<'a> {
    method: &'a str,
    path: &'a str,
    token: &'a str,
    body: Option<serde_json::Value>,
}

async fn send_while_held(
    app: &axum::Router,
    state: &AppState,
    row: &ScheduledMessage,
    tx: sqlx::Transaction<'static, sqlx::Postgres>,
    request: Request<'_>,
) -> (StatusCode, serde_json::Value) {
    let commit = async {
        wait_until_blocked(&state.pool, 1).await;
        tx.commit().await.expect("commit");
    };
    let uri = format!("/api/v1/scheduled-messages/{}{}", row.id, request.path);
    let answer = send(app, request.method, &uri, Some(request.token), request.body);
    let (answer, ()) = tokio::join!(answer, commit);
    answer
}

async fn send_while_delivering(
    app: &axum::Router,
    state: &AppState,
    row: &ScheduledMessage,
    request: Request<'_>,
) -> (StatusCode, serde_json::Value) {
    let mut tx = state.pool.begin().await.expect("begin");
    assert!(state
        .scheduled_repo
        .complete_in(&mut tx, row, false)
        .await
        .expect("complete"));
    send_while_held(app, state, row, tx, request).await
}

async fn channel_message_count(state: &crate::state::AppState, ch_id: Uuid) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM messages WHERE channel_id = $1")
        .bind(ch_id)
        .fetch_one(&state.pool)
        .await
        .expect("count messages")
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_message_from_someone_removed_from_the_channel_is_not_delivered(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "sched-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Reauth WS").await;
    let ch_id = seed_channel(&state, ws_id, owner_id, "private-room", true).await;

    let (author_id, _) = seed(&state, "sched-author", false).await;
    add_ws_member(&state, ws_id, author_id, "member").await;
    state
        .workspace_service
        .repo()
        .add_channel_member(
            ch_id,
            author_id,
            &crate::workspace::models::ChannelRole::Member,
        )
        .await
        .expect("add to channel");

    let scheduled = queue_due(&state, ws_id, author_id, ch_id).await;

    state
        .workspace_service
        .repo()
        .remove_channel_member(ch_id, author_id)
        .await
        .expect("remove from channel");

    let failure = deliver_due(&state, &scheduled).await.expect_err("refused");
    assert_eq!(
        failure,
        crate::scheduled::executor::DeliveryFailure::NotAuthorized
    );
    assert_eq!(
        channel_message_count(&state, ch_id).await,
        0,
        "nothing may be written on behalf of a removed member"
    );

    let recorded: Option<String> =
        sqlx::query_scalar("SELECT failure FROM scheduled_messages WHERE id = $1")
            .bind(scheduled.id)
            .fetch_one(&state.pool)
            .await
            .expect("row");
    assert_eq!(recorded.as_deref(), Some("not_authorized"));
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_message_from_someone_removed_from_the_workspace_is_not_delivered(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "sched-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Reauth WS").await;
    let ch_id = seed_channel(&state, ws_id, owner_id, "main", false).await;

    let (author_id, _) = seed(&state, "sched-author", false).await;
    add_ws_member(&state, ws_id, author_id, "member").await;

    let scheduled = queue_due(&state, ws_id, author_id, ch_id).await;

    state
        .workspace_service
        .repo()
        .remove_member(ws_id, author_id)
        .await
        .expect("remove from workspace");

    let failure = deliver_due(&state, &scheduled).await.expect_err("refused");
    assert_eq!(
        failure,
        crate::scheduled::executor::DeliveryFailure::NotAuthorized
    );
    assert_eq!(channel_message_count(&state, ch_id).await, 0);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_message_from_a_suspended_author_is_not_delivered(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "sched-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Suspended WS").await;
    let ch_id = seed_channel(&state, ws_id, owner_id, "main", false).await;
    let (author_id, _) = seed(&state, "sched-author", false).await;
    add_ws_member(&state, ws_id, author_id, "member").await;

    let scheduled = queue_due(&state, ws_id, author_id, ch_id).await;
    sqlx::query("UPDATE users SET status = 'suspended' WHERE id = $1")
        .bind(author_id)
        .execute(&state.pool)
        .await
        .expect("suspend");

    let failure = deliver_due(&state, &scheduled).await.expect_err("refused");
    assert_eq!(
        failure,
        crate::scheduled::executor::DeliveryFailure::AuthorInactive
    );
    assert_eq!(channel_message_count(&state, ch_id).await, 0);
    let recorded: Option<String> =
        sqlx::query_scalar("SELECT failure FROM scheduled_messages WHERE id = $1")
            .bind(scheduled.id)
            .fetch_one(&state.pool)
            .await
            .expect("row");
    assert_eq!(recorded.as_deref(), Some("author_inactive"));
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_message_to_an_archived_channel_is_not_delivered(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "sched-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Reauth WS").await;
    let ch_id = seed_channel(&state, ws_id, owner_id, "going-away", false).await;

    let scheduled = queue_due(&state, ws_id, owner_id, ch_id).await;

    state
        .workspace_service
        .repo()
        .set_archived(&mut state.pool.acquire().await.expect("conn"), ch_id, true)
        .await
        .expect("archive");

    let failure = deliver_due(&state, &scheduled).await.expect_err("refused");
    assert_eq!(
        failure,
        crate::scheduled::executor::DeliveryFailure::ChannelArchived
    );
    assert_eq!(channel_message_count(&state, ch_id).await, 0);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_message_into_a_deleted_workspace_is_not_delivered(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "sched-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Doomed WS").await;
    let ch_id = seed_channel(&state, ws_id, owner_id, "main", false).await;

    let scheduled = queue_due(&state, ws_id, owner_id, ch_id).await;

    state
        .workspace_service
        .repo()
        .soft_delete_workspace(ws_id)
        .await
        .expect("soft delete");

    let failure = deliver_due(&state, &scheduled).await.expect_err("refused");
    assert_eq!(
        failure,
        crate::scheduled::executor::DeliveryFailure::WorkspaceUnavailable
    );
    assert_eq!(channel_message_count(&state, ch_id).await, 0);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_dm_from_a_removed_participant_is_not_delivered(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "sched-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "DM Reauth WS").await;
    let (partner_id, _) = seed(&state, "sched-partner", false).await;
    add_ws_member(&state, ws_id, partner_id, "member").await;

    let (_, conv) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/conversations"),
        Some(&owner_token),
        Some(json!({ "participant_ids": [partner_id] })),
    )
    .await;
    let conv_id: Uuid = conv["id"].as_str().expect("id").parse().expect("uuid");

    let scheduled = queue_due(&state, ws_id, partner_id, conv_id).await;

    sqlx::query("DELETE FROM channel_members WHERE channel_id = $1 AND user_id = $2")
        .bind(conv_id)
        .bind(partner_id)
        .execute(&state.pool)
        .await
        .expect("drop the participant");

    let failure = deliver_due(&state, &scheduled).await.expect_err("refused");
    assert_eq!(
        failure,
        crate::scheduled::executor::DeliveryFailure::NotAuthorized
    );

    let delivered: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM messages WHERE channel_id = $1")
        .bind(conv_id)
        .fetch_one(&state.pool)
        .await
        .expect("count");
    assert_eq!(delivered, 0);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_dm_to_someone_who_left_the_workspace_says_who_is_missing(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "sched-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Departed WS").await;
    let (partner_id, _) = seed(&state, "sched-partner", false).await;
    add_ws_member(&state, ws_id, partner_id, "member").await;

    let (_, conv) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/conversations"),
        Some(&owner_token),
        Some(json!({ "participant_ids": [partner_id] })),
    )
    .await;
    let conv_id: Uuid = conv["id"].as_str().expect("id").parse().expect("uuid");
    let scheduled = queue_due(&state, ws_id, owner_id, conv_id).await;

    let (status, _) = send(
        &app,
        "DELETE",
        &format!("/api/v1/workspaces/{ws_id}/members/{partner_id}"),
        Some(&owner_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let failure = deliver_due(&state, &scheduled).await.expect_err("refused");
    assert_eq!(
        failure,
        crate::scheduled::executor::DeliveryFailure::RecipientLeft
    );
    assert_eq!(channel_message_count(&state, conv_id).await, 0);
    let recorded: Option<String> =
        sqlx::query_scalar("SELECT failure FROM scheduled_messages WHERE id = $1")
            .bind(scheduled.id)
            .fetch_one(&state.pool)
            .await
            .expect("row");
    assert_eq!(recorded.as_deref(), Some("recipient_left"));
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_refused_delivery_tells_the_author(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "sched-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Notify WS").await;
    let ch_id = seed_channel(&state, ws_id, owner_id, "going-away", false).await;

    let scheduled = queue_due(&state, ws_id, owner_id, ch_id).await;
    state
        .workspace_service
        .repo()
        .set_archived(&mut state.pool.acquire().await.expect("conn"), ch_id, true)
        .await
        .expect("archive");
    let _ = deliver_due(&state, &scheduled).await;

    let notifications = state
        .notification_repo
        .list_for_user(owner_id, ws_id, 50, 0)
        .await
        .expect("list notifications");
    let told = notifications.iter().any(|n| {
        n.data.notice == Some(crate::notifications::models::SystemNotice::NotDelivered)
            && n.data.failure.as_deref() == Some("channel_archived")
            && n.body.is_none()
    });
    assert!(
        told,
        "a message that evaporates without a word is worse than one that fails loudly"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_failed_message_stays_visible_to_its_author(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "sched-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Visible WS").await;
    let ch_id = seed_channel(&state, ws_id, owner_id, "going-away", false).await;

    let scheduled = queue_due(&state, ws_id, owner_id, ch_id).await;
    state
        .workspace_service
        .repo()
        .set_archived(&mut state.pool.acquire().await.expect("conn"), ch_id, true)
        .await
        .expect("archive");
    let _ = deliver_due(&state, &scheduled).await;

    let (status, body) = send(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{ws_id}/scheduled-messages"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    let listed = body["data"]
        .as_array()
        .expect("data array")
        .iter()
        .find(|m| m["id"] == scheduled.id.to_string())
        .expect("the failed message is still listed");
    assert_eq!(listed["failure"], "channel_archived");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_failed_message_can_be_sent_again_or_removed(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "sched-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Retry WS").await;
    let ch_id = seed_channel(&state, ws_id, owner_id, "back-room", true).await;
    let (author_id, _, token) = seed_and_login(&app, &state, "sched-author", false).await;
    add_ws_member(&state, ws_id, author_id, "member").await;
    let members = &state.workspace_service.repo();
    let member = crate::workspace::models::ChannelRole::Member;
    members
        .add_channel_member(ch_id, author_id, &member)
        .await
        .expect("join");

    let retried = queue_due(&state, ws_id, author_id, ch_id).await;
    let removed = queue_due(&state, ws_id, author_id, ch_id).await;
    members
        .remove_channel_member(ch_id, author_id)
        .await
        .expect("leave");
    assert_eq!(dispatch_due(&state).await, 0);

    let send_now = |id: Uuid| {
        let app = app.clone();
        let token = token.clone();
        async move {
            send(
                &app,
                "POST",
                &format!("/api/v1/scheduled-messages/{id}/send"),
                Some(&token),
                None,
            )
            .await
        }
    };
    let (status, body) = send_now(retried.id).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body:?}");
    assert_eq!(channel_message_count(&state, ch_id).await, 0);

    members
        .add_channel_member(ch_id, author_id, &member)
        .await
        .expect("rejoin");
    let (status, body) = send_now(retried.id).await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    assert_eq!(channel_message_count(&state, ch_id).await, 1);
    assert_eq!(stored(&state, retried.id).await.failure, None);
    let (status, _) = send_now(retried.id).await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "a sent message is not sent twice"
    );

    let (status, body) = send(
        &app,
        "DELETE",
        &format!("/api/v1/scheduled-messages/{}", removed.id),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");

    let (_, listed) = send(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{ws_id}/scheduled-messages"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(listed["data"].as_array().expect("data").len(), 0);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn removal_cancels_pending_messages_for_that_scope(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "sched-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Cancel WS").await;
    let ch_id = seed_channel(&state, ws_id, owner_id, "main", false).await;
    let other_ch = seed_channel(&state, ws_id, owner_id, "elsewhere", false).await;

    let (author_id, _, author_token) = seed_and_login(&app, &state, "sched-author", false).await;
    add_ws_member(&state, ws_id, author_id, "member").await;
    for channel in [ch_id, other_ch] {
        state
            .workspace_service
            .repo()
            .add_channel_member(
                channel,
                author_id,
                &crate::workspace::models::ChannelRole::Member,
            )
            .await
            .expect("add to channel");
    }

    let in_channel = queue_due(&state, ws_id, author_id, ch_id).await;
    let elsewhere = queue_due(&state, ws_id, author_id, other_ch).await;

    let (status, _) = send(
        &app,
        "DELETE",
        &format!("/api/v1/channels/{ch_id}/members/{author_id}"),
        Some(&owner_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let canceled: Option<chrono::DateTime<Utc>> =
        sqlx::query_scalar("SELECT canceled_at FROM scheduled_messages WHERE id = $1")
            .bind(in_channel.id)
            .fetch_one(&state.pool)
            .await
            .expect("row");
    assert!(canceled.is_some(), "leaving a channel cancels its queue");

    let untouched: Option<chrono::DateTime<Utc>> =
        sqlx::query_scalar("SELECT canceled_at FROM scheduled_messages WHERE id = $1")
            .bind(elsewhere.id)
            .fetch_one(&state.pool)
            .await
            .expect("row");
    assert!(
        untouched.is_none(),
        "a message queued for another channel is not collateral"
    );

    let (status, _) = send(
        &app,
        "DELETE",
        &format!("/api/v1/workspaces/{ws_id}/members/{author_id}"),
        Some(&owner_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let now_canceled: Option<chrono::DateTime<Utc>> =
        sqlx::query_scalar("SELECT canceled_at FROM scheduled_messages WHERE id = $1")
            .bind(elsewhere.id)
            .fetch_one(&state.pool)
            .await
            .expect("row");
    assert!(
        now_canceled.is_some(),
        "leaving the workspace cancels everything queued in it"
    );
    let _ = author_token;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn two_workers_on_one_row_send_it_once(pool: PgPool) {
    let (_, state) = app_and_state(pool).await;
    let (owner_id, _) = seed(&state, "sched-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Two Workers WS").await;
    let ch_id = seed_channel(&state, ws_id, owner_id, "main", false).await;
    let row = queue_due(&state, ws_id, owner_id, ch_id).await;

    let (first, second) = tokio::join!(deliver_due(&state, &row), deliver_due(&state, &row));
    let outcomes = [first.expect("first"), second.expect("second")];
    assert!(outcomes.contains(&Outcome::Sent), "{outcomes:?}");
    assert!(outcomes.contains(&Outcome::Superseded), "{outcomes:?}");
    assert_eq!(channel_message_count(&state, ch_id).await, 1);
    assert_eq!(created_events(&state, ch_id).await, 1);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_rolled_back_stamp_leaves_the_message_due(pool: PgPool) {
    let (_, state) = app_and_state(pool).await;
    let (owner_id, _) = seed(&state, "sched-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Cut Off WS").await;
    let ch_id = seed_channel(&state, ws_id, owner_id, "main", false).await;
    let row = queue_due(&state, ws_id, owner_id, ch_id).await;

    let mut tx = state.pool.begin().await.expect("begin");
    assert!(state
        .scheduled_repo
        .complete_in(&mut tx, &row, false)
        .await
        .expect("complete"));
    tx.rollback().await.expect("rollback");
    assert!(stored(&state, row.id).await.sent_at.is_none());

    assert_eq!(dispatch_due(&state).await, 1);
    assert_eq!(channel_message_count(&state, ch_id).await, 1);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_failure_after_the_stamp_rolls_everything_back(pool: PgPool) {
    let (_, state) = app_and_state(pool).await;
    let (owner_id, _) = seed(&state, "sched-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Rolled Back WS").await;
    let ch_id = seed_channel(&state, ws_id, owner_id, "main", false).await;
    let row = queue_due(&state, ws_id, owner_id, ch_id).await;

    break_posting(&state).await;
    let failure = deliver_due(&state, &row).await.expect_err("no outbox");
    assert!(
        matches!(failure, DeliveryFailure::Internal(_)),
        "{failure:?}"
    );
    repair_posting(&state).await;
    assert_eq!(channel_message_count(&state, ch_id).await, 0);
    assert_eq!(created_events(&state, ch_id).await, 0);
    let after = stored(&state, row.id).await;
    assert_eq!(after.sent_at, None);
    assert_eq!(after.failure, None);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_message_that_keeps_failing_is_given_up_and_its_author_told(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "sched-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Given Up WS").await;
    let ch_id = seed_channel(&state, ws_id, owner_id, "main", false).await;
    let row = queue_due(&state, ws_id, owner_id, ch_id).await;
    let mut dispatcher = Dispatcher::default();
    let start = Instant::now();

    break_posting(&state).await;
    for tried_at in [start, start + RETRY_FOR - StdDuration::from_secs(1)] {
        assert_eq!(dispatcher.pass(&state, tried_at).await, 0);
        let after = stored(&state, row.id).await;
        assert_eq!((after.sent_at, after.failure), (None, None));
        assert_eq!(not_delivered_notices(&state, owner_id, ws_id).await, 0);
    }
    assert_eq!(dispatcher.pass(&state, start + RETRY_FOR).await, 0);
    let after = stored(&state, row.id).await;
    assert_eq!(after.failure.as_deref(), Some("internal_error"));
    assert!(after.sent_at.is_some());
    assert_eq!(not_delivered_notices(&state, owner_id, ws_id).await, 1);
    repair_posting(&state).await;

    let (status, listed) = send(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{ws_id}/scheduled-messages"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed:?}");
    assert_eq!(listed["data"][0]["id"], row.id.to_string());
    assert_eq!(listed["data"][0]["failure"], "internal_error");

    assert_eq!(dispatcher.pass(&state, start + RETRY_FOR * 2).await, 0);
    assert_eq!(channel_message_count(&state, ch_id).await, 0);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_message_an_hour_late_survives_a_failed_try(pool: PgPool) {
    let (_, state) = app_and_state(pool).await;
    let (owner_id, _) = seed(&state, "sched-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "After Outage WS").await;
    let ch_id = seed_channel(&state, ws_id, owner_id, "main", false).await;
    let send_at = Utc::now() - Duration::hours(1);
    let row = queue(&state, ws_id, owner_id, ch_id, send_at, &[]).await;
    let mut dispatcher = Dispatcher::default();
    let start = Instant::now();

    break_posting(&state).await;
    assert_eq!(dispatcher.pass(&state, start).await, 0);
    let after = stored(&state, row.id).await;
    assert_eq!((after.sent_at, after.failure), (None, None));
    repair_posting(&state).await;

    let next = start + StdDuration::from_secs(15);
    assert_eq!(dispatcher.pass(&state, next).await, 1);
    assert_eq!(channel_message_count(&state, ch_id).await, 1);
    assert_eq!(not_delivered_notices(&state, owner_id, ws_id).await, 0);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_new_time_or_an_unreadable_queue_starts_the_window_again(pool: PgPool) {
    let (_, state) = app_and_state(pool).await;
    let (owner_id, _) = seed(&state, "sched-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Fresh Window WS").await;
    let ch_id = seed_channel(&state, ws_id, owner_id, "main", false).await;
    let row = queue_due(&state, ws_id, owner_id, ch_id).await;
    let mut dispatcher = Dispatcher::default();
    let start = Instant::now();
    break_posting(&state).await;
    assert_eq!(dispatcher.pass(&state, start).await, 0);

    sqlx::query("UPDATE scheduled_messages SET send_at = send_at + INTERVAL '1 second'")
        .execute(&state.pool)
        .await
        .expect("move");
    let moved = start + RETRY_FOR;
    assert_eq!(dispatcher.pass(&state, moved).await, 0);
    assert_eq!(stored(&state, row.id).await.failure, None);

    rename_table(
        &state,
        "ALTER TABLE scheduled_messages RENAME TO scheduled_messages_away",
    )
    .await;
    let unreadable = moved + StdDuration::from_secs(15);
    assert_eq!(dispatcher.pass(&state, unreadable).await, 0);
    rename_table(
        &state,
        "ALTER TABLE scheduled_messages_away RENAME TO scheduled_messages",
    )
    .await;
    let back = moved + RETRY_FOR;
    assert_eq!(dispatcher.pass(&state, back).await, 0);
    assert_eq!(stored(&state, row.id).await.failure, None);

    assert_eq!(dispatcher.pass(&state, back + RETRY_FOR).await, 0);
    assert_eq!(
        stored(&state, row.id).await.failure.as_deref(),
        Some("internal_error")
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn canceling_loses_to_a_delivery_in_progress(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "sched-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Cancel Race WS").await;
    let ch_id = seed_channel(&state, ws_id, owner_id, "main", false).await;
    let row = queue_due(&state, ws_id, owner_id, ch_id).await;

    let (status, body) = send_while_delivering(
        &app,
        &state,
        &row,
        Request {
            method: "DELETE",
            path: "",
            token: &token,
            body: None,
        },
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body:?}");
    assert_eq!(body["error"], "That message has already been sent");
    assert_eq!(stored(&state, row.id).await.canceled_at, None);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn rescheduling_loses_to_a_delivery_in_progress(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "sched-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Reschedule Race WS").await;
    let ch_id = seed_channel(&state, ws_id, owner_id, "main", false).await;
    let row = queue_due(&state, ws_id, owner_id, ch_id).await;

    let later = Some(json!({ "send_at": in_an_hour() }));
    let (status, body) = send_while_delivering(
        &app,
        &state,
        &row,
        Request {
            method: "PATCH",
            path: "",
            token: &token,
            body: later,
        },
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body:?}");
    assert_eq!(body["error"], "That message has already been sent");
    let after = stored(&state, row.id).await;
    assert!(after.sent_at.is_some());
    assert_eq!(after.send_at, row.send_at);
    assert_eq!(dispatch_due(&state).await, 0);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn send_now_loses_to_a_delivery_in_progress(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "sched-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Send Now Race WS").await;
    let ch_id = seed_channel(&state, ws_id, owner_id, "main", false).await;
    let row = queue_due(&state, ws_id, owner_id, ch_id).await;

    let (status, body) = send_while_delivering(&app, &state, &row, send_now(&token)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body:?}");
    assert_eq!(body["error"], "That message has already been sent");
    assert_eq!(channel_message_count(&state, ch_id).await, 0);
}

fn send_now(token: &str) -> Request<'_> {
    Request {
        method: "POST",
        path: "/send",
        token,
        body: None,
    }
}

#[test_macros::db_test(migrations = "../migrations")]
async fn send_now_says_whether_the_message_was_canceled_or_moved(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "sched-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Send Now Reasons WS").await;
    let ch_id = seed_channel(&state, ws_id, owner_id, "main", false).await;
    let canceled = queue_due(&state, ws_id, owner_id, ch_id).await;
    let moved = queue_due(&state, ws_id, owner_id, ch_id).await;

    let mut tx = state.pool.begin().await.expect("begin");
    assert!(state
        .scheduled_repo
        .cancel_in(&mut tx, canceled.id)
        .await
        .expect("cancel"));
    let (status, body) = send_while_held(&app, &state, &canceled, tx, send_now(&token)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body:?}");
    assert_eq!(body["error"], "That message was already canceled");

    let mut tx = state.pool.begin().await.expect("begin");
    let later = Utc::now() + Duration::hours(1);
    assert!(state
        .scheduled_repo
        .reschedule_in(&mut tx, moved.id, later)
        .await
        .expect("reschedule")
        .is_some());
    let (status, body) = send_while_held(&app, &state, &moved, tx, send_now(&token)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body:?}");
    assert_eq!(body["error"], "That message was moved to another time");

    assert_eq!(channel_message_count(&state, ch_id).await, 0);
    let after = stored(&state, moved.id).await;
    assert_eq!((after.sent_at, after.failure), (None, None));
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_stale_listing_does_not_send_a_moved_or_canceled_message(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "sched-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Stale Listing WS").await;
    let ch_id = seed_channel(&state, ws_id, owner_id, "main", false).await;
    let moved = queue_due(&state, ws_id, owner_id, ch_id).await;
    let canceled = queue_due(&state, ws_id, owner_id, ch_id).await;

    let (status, body) = send(
        &app,
        "PATCH",
        &format!("/api/v1/scheduled-messages/{}", moved.id),
        Some(&token),
        Some(json!({ "send_at": in_an_hour() })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    let (status, body) = send(
        &app,
        "DELETE",
        &format!("/api/v1/scheduled-messages/{}", canceled.id),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");

    assert_eq!(deliver_due(&state, &moved).await, Ok(Outcome::Superseded));
    assert_eq!(
        deliver_due(&state, &canceled).await,
        Ok(Outcome::Superseded)
    );
    assert_eq!(channel_message_count(&state, ch_id).await, 0);
    let after = stored(&state, moved.id).await;
    assert_eq!(after.sent_at, None);
    assert!(after.send_at > Utc::now());
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_stale_refusal_leaves_a_moved_message_alone(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "sched-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Stale Refusal WS").await;
    let ch_id = seed_channel(&state, ws_id, owner_id, "going-away", false).await;
    let row = queue_due(&state, ws_id, owner_id, ch_id).await;

    let (status, body) = send(
        &app,
        "PATCH",
        &format!("/api/v1/scheduled-messages/{}", row.id),
        Some(&token),
        Some(json!({ "send_at": in_an_hour() })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    set_archived(&state, ch_id, true).await;

    assert_eq!(
        deliver_due(&state, &row).await,
        Err(DeliveryFailure::ChannelArchived)
    );
    let after = stored(&state, row.id).await;
    assert_eq!(after.failure, None);
    assert_eq!(after.sent_at, None);
    assert_eq!(not_delivered_notices(&state, owner_id, ws_id).await, 0);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_refusal_seen_by_two_workers_tells_the_author_once(pool: PgPool) {
    let (_, state) = app_and_state(pool).await;
    let (owner_id, _) = seed(&state, "sched-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Told Once WS").await;
    let ch_id = seed_channel(&state, ws_id, owner_id, "going-away", false).await;
    let row = queue_due(&state, ws_id, owner_id, ch_id).await;
    set_archived(&state, ch_id, true).await;

    for _ in 0..2 {
        assert_eq!(
            deliver_due(&state, &row).await,
            Err(DeliveryFailure::ChannelArchived)
        );
    }
    assert_eq!(not_delivered_notices(&state, owner_id, ws_id).await, 1);

    set_archived(&state, ch_id, false).await;
    assert_eq!(
        deliver_due(&state, &row).await,
        Ok(Outcome::Superseded),
        "a failed message is the author's to send again"
    );
    assert_eq!(channel_message_count(&state, ch_id).await, 0);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_database_error_is_not_a_refusal(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "sched-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Broken Database WS").await;
    let ch_id = seed_channel(&state, ws_id, owner_id, "main", false).await;

    let row = queue_due(&state, ws_id, owner_id, ch_id).await;
    rename_table(
        &state,
        "ALTER TABLE channel_members RENAME TO channel_members_away",
    )
    .await;
    let failure = deliver_due(&state, &row).await.expect_err("no table");
    assert!(
        matches!(failure, DeliveryFailure::Internal(_)),
        "{failure:?}"
    );
    let after = stored(&state, row.id).await;
    assert_eq!((after.sent_at, after.failure), (None, None));
    rename_table(
        &state,
        "ALTER TABLE channel_members_away RENAME TO channel_members",
    )
    .await;
    assert_eq!(dispatch_due(&state).await, 1);

    let (status, root) = send(
        &app,
        "POST",
        &format!("/api/v1/channels/{ch_id}/messages"),
        Some(&token),
        Some(json!({ "content": "the root" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{root:?}");
    let root_id: Uuid = root["id"].as_str().expect("id").parse().expect("uuid");
    let reply = state
        .scheduled_repo
        .create(crate::scheduled::repo::NewScheduledMessage {
            workspace_id: ws_id,
            user_id: owner_id,
            channel_id: ch_id,
            content: "a reply",
            send_at: Utc::now() - Duration::seconds(5),
            attachment_ids: &[],
            thread_parent_id: Some(root_id),
            also_in_channel: false,
        })
        .await
        .expect("queue a reply");
    rename_table(&state, "ALTER TABLE messages RENAME TO messages_away").await;
    let failure = deliver_due(&state, &reply).await.expect_err("no table");
    assert!(
        matches!(failure, DeliveryFailure::Internal(_)),
        "{failure:?}"
    );
    let after = stored(&state, reply.id).await;
    assert_eq!((after.sent_at, after.failure), (None, None));
    rename_table(&state, "ALTER TABLE messages_away RENAME TO messages").await;
    assert_eq!(dispatch_due(&state).await, 1);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn send_now_records_its_failure_at_once(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "sched-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Send Now Failure WS").await;
    let ch_id = seed_channel(&state, ws_id, owner_id, "main", false).await;
    let send_at = Utc::now() + Duration::hours(1);
    let row = queue(&state, ws_id, owner_id, ch_id, send_at, &[]).await;

    break_posting(&state).await;
    let (status, body) = send(
        &app,
        "POST",
        &format!("/api/v1/scheduled-messages/{}/send", row.id),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body:?}");
    assert_eq!(body["error"], "The server could not deliver it.");
    repair_posting(&state).await;
    let after = stored(&state, row.id).await;
    assert_eq!(after.failure.as_deref(), Some("internal_error"));
    assert_eq!(channel_message_count(&state, ch_id).await, 0);
    assert_eq!(
        not_delivered_notices(&state, owner_id, ws_id).await,
        0,
        "the answer already told them"
    );
}
