use sqlx::PgPool;
use uuid::Uuid;

use super::common::*;
use crate::messaging::stream_group::{Delivery, StreamGroup};

async fn stream_len(state: &crate::state::AppState, workspace_id: Uuid) -> i64 {
    let mut conn = state.redis.clone();
    redis::cmd("XLEN")
        .arg(crate::messaging::publisher::workspace_stream(workspace_id))
        .query_async(&mut conn)
        .await
        .unwrap_or(0)
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_durable_event_lands_in_its_workspace_log(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "stream-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Stream WS").await;
    let ch = seed_channel(&state, ws, owner_id, "main", false).await;

    let before = stream_len(&state, ws).await;
    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/channels/{ch}/messages"),
        Some(&token),
        Some(serde_json::json!({ "content": "durable" })),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);

    assert_eq!(
        stream_len(&state, ws).await,
        before + 1,
        "a message is replayable, so it is written to the workspace log"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn an_ephemeral_event_is_not_written_to_the_log(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "stream-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Stream WS").await;

    let before = stream_len(&state, ws).await;
    let _ = state
        .publisher
        .publish_scoped(
            "typing.indicator",
            ws,
            serde_json::json!({ "channel_id": Uuid::new_v4() }),
        )
        .await;

    assert_eq!(
        stream_len(&state, ws).await,
        before,
        "replaying a typing indicator is not recovery, so it never enters the log"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn two_worker_replicas_each_see_an_event_once(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "stream-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Stream WS").await;
    let ch = seed_channel(&state, ws, owner_id, "main", false).await;

    let redis_url = state.config.redis_url.clone();

    // One message first so the stream and its index entry exist, then both
    // replicas join and drain it. From here the group is caught up and anything
    // new is delivered to exactly one of them.
    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/channels/{ch}/messages"),
        Some(&token),
        Some(serde_json::json!({ "content": "warm up" })),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);

    let group_name = format!("test-workers-{}", Uuid::new_v4());
    let mut first = StreamGroup::connect(&redis_url, &group_name)
        .await
        .expect("first replica");
    let mut second = StreamGroup::connect(&redis_url, &group_name)
        .await
        .expect("second replica");

    for replica in [&mut first, &mut second] {
        for delivery in replica.next_batch().await {
            replica.settle(&delivery, true).await;
        }
    }

    for i in 0..4 {
        let (status, _) = send(
            &app,
            "POST",
            &format!("/api/v1/channels/{ch}/messages"),
            Some(&token),
            Some(serde_json::json!({ "content": format!("work {i}") })),
        )
        .await;
        assert_eq!(status, axum::http::StatusCode::OK);
    }

    // The group reads every workspace stream, which is what a real worker wants
    // and what makes this test share a Redis with the others — so only this
    // channel's events are counted.
    let mine = |delivery: &crate::messaging::stream_group::Delivery| {
        delivery
            .event
            .payload
            .get("channel_id")
            .and_then(|v| v.as_str())
            == Some(&ch.to_string())
            && delivery
                .event
                .payload
                .get("content")
                .and_then(|v| v.as_str())
                .is_some_and(|c| c.starts_with("work "))
    };

    // A deadline rather than a fixed number of rounds: the group reads every
    // workspace stream, so on a busy Redis a round can come back full of another
    // test's events. What is being asserted is exactly-once delivery, not how
    // few polls it takes.
    let mut seen: Vec<Uuid> = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while std::time::Instant::now() < deadline {
        for delivery in first.next_batch().await {
            if mine(&delivery) {
                seen.push(delivery.event.id);
            }
            first.settle(&delivery, true).await;
        }
        for delivery in second.next_batch().await {
            if mine(&delivery) {
                seen.push(delivery.event.id);
            }
            second.settle(&delivery, true).await;
        }
        if seen.len() >= 4 {
            break;
        }
    }

    assert_eq!(seen.len(), 4, "every event reaches the group exactly once");
    let unique: std::collections::HashSet<Uuid> = seen.iter().copied().collect();
    assert_eq!(
        unique.len(),
        seen.len(),
        "two replicas must not both process the same event"
    );
}

fn is_work(delivery: &crate::messaging::stream_group::Delivery, channel: Uuid) -> bool {
    delivery
        .event
        .payload
        .get("channel_id")
        .and_then(|v| v.as_str())
        == Some(&channel.to_string())
        && delivery
            .event
            .payload
            .get("content")
            .and_then(|v| v.as_str())
            == Some("work")
}

async fn drain(group: &mut StreamGroup) {
    for delivery in group.next_batch().await {
        group.settle(&delivery, true).await;
    }
}

async fn read_without_ack(group: &mut StreamGroup, channel: Uuid) -> Option<Delivery> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while std::time::Instant::now() < deadline {
        let mut found = None;
        for delivery in group.next_batch().await {
            if is_work(&delivery, channel) {
                found = Some(delivery);
            } else {
                group.settle(&delivery, true).await;
            }
        }
        if found.is_some() {
            return found;
        }
    }
    None
}

#[test_macros::db_test(migrations = "../migrations")]
async fn an_event_held_by_a_dead_replica_is_claimed_by_a_live_one(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "stream-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Stream WS").await;
    let ch = seed_channel(&state, ws, owner_id, "main", false).await;
    let redis_url = state.config.redis_url.clone();
    let group_name = format!("test-claim-{}", Uuid::new_v4());

    // The group only learns about a workspace stream when it refreshes its
    // index, so the stream has to exist before the replica joins.
    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/channels/{ch}/messages"),
        Some(&token),
        Some(serde_json::json!({ "content": "warm up" })),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);

    let mut first = StreamGroup::connect(&redis_url, &group_name)
        .await
        .expect("first replica");
    drain(&mut first).await;

    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/channels/{ch}/messages"),
        Some(&token),
        Some(serde_json::json!({ "content": "work" })),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);

    let held = read_without_ack(&mut first, ch)
        .await
        .expect("the first replica receives the event")
        .event
        .id;
    drop(first);

    let mut second = StreamGroup::connect(&redis_url, &group_name)
        .await
        .expect("second replica")
        .claim_min_idle(std::time::Duration::ZERO);

    let mut claimed = None;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while std::time::Instant::now() < deadline && claimed.is_none() {
        for delivery in second.next_batch().await {
            if is_work(&delivery, ch) {
                claimed = Some(delivery.event.id);
            }
            second.settle(&delivery, true).await;
        }
    }

    assert_eq!(
        claimed,
        Some(held),
        "an event left unacknowledged by a replica that died is redelivered to a live one"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn an_event_that_keeps_killing_its_consumer_is_dropped(pool: PgPool) {
    use crate::messaging::stream_group::MAX_DELIVERIES;

    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "stream-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Stream WS").await;
    let ch = seed_channel(&state, ws, owner_id, "main", false).await;
    let redis_url = state.config.redis_url.clone();
    let group_name = format!("test-poison-{}", Uuid::new_v4());

    let mut first = StreamGroup::connect(&redis_url, &group_name)
        .await
        .expect("first replica");
    drain(&mut first).await;

    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/channels/{ch}/messages"),
        Some(&token),
        Some(serde_json::json!({ "content": "work" })),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);

    let mut deliveries = 0;
    if read_without_ack(&mut first, ch).await.is_some() {
        deliveries += 1;
    }
    drop(first);

    for _ in 0..(MAX_DELIVERIES + 2) {
        let mut replica = StreamGroup::connect(&redis_url, &group_name)
            .await
            .expect("replacement replica")
            .claim_min_idle(std::time::Duration::ZERO);
        let mut seen = false;
        for delivery in replica.next_batch().await {
            if is_work(&delivery, ch) {
                seen = true;
            } else {
                replica.settle(&delivery, true).await;
            }
        }
        if seen {
            deliveries += 1;
        }
    }

    assert_eq!(
        deliveries, MAX_DELIVERIES,
        "an event is redelivered a bounded number of times, then acknowledged and dropped"
    );
}

async fn say(app: &axum::Router, token: &str, channel: Uuid, content: &str) {
    let (status, body) = send(
        app,
        "POST",
        &format!("/api/v1/channels/{channel}/messages"),
        Some(token),
        Some(serde_json::json!({ "content": content })),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{body:?}");
}

async fn pending(state: &crate::state::AppState, workspace_id: Uuid, group: &str) -> usize {
    let mut conn = state.redis.clone();
    let reply: redis::streams::StreamPendingReply = redis::cmd("XPENDING")
        .arg(crate::messaging::publisher::workspace_stream(workspace_id))
        .arg(group)
        .query_async(&mut conn)
        .await
        .expect("pending entries");
    reply.count()
}

async fn notified(state: &crate::state::AppState, user_id: Uuid) -> Vec<String> {
    sqlx::query_scalar("SELECT notification_type::text FROM notifications WHERE user_id = $1")
        .bind(user_id)
        .fetch_all(&state.pool)
        .await
        .expect("notifications")
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_group_lost_on_a_live_stream_is_recreated(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "stream-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Stream WS").await;
    let ch = seed_channel(&state, ws, owner_id, "main", false).await;
    let group_name = format!("test-lost-group-{}", Uuid::new_v4());

    say(&app, &token, ch, "warm up").await;
    let mut replica = StreamGroup::connect(&state.config.redis_url, &group_name)
        .await
        .expect("replica");
    drain(&mut replica).await;

    let mut conn = state.redis.clone();
    let destroyed: i64 = redis::cmd("XGROUP")
        .arg("DESTROY")
        .arg(crate::messaging::publisher::workspace_stream(ws))
        .arg(&group_name)
        .query_async(&mut conn)
        .await
        .expect("destroy the group");
    assert_eq!(destroyed, 1, "the replica had joined the stream");

    say(&app, &token, ch, "work").await;
    assert!(
        read_without_ack(&mut replica, ch).await.is_some(),
        "the same replica joins the stream again without a restart"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn an_event_whose_handler_failed_is_handled_on_a_later_pass(pool: PgPool) {
    use crate::notifications::consumer::handle;

    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "stream-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Stream WS").await;
    let ch = seed_channel(&state, ws, owner_id, "main", false).await;
    let (member_id, _) = seed(&state, "stream-member", false).await;
    add_ws_member(&state, ws, member_id, "member").await;
    state
        .workspace_service
        .repo
        .add_channel_member(
            ch,
            member_id,
            &crate::workspace::models::ChannelRole::Member,
        )
        .await
        .expect("join");
    state
        .notification_repo
        .set_keywords(ws, member_id, &["work".to_string()])
        .await
        .expect("keywords");
    let group_name = format!("test-unhandled-{}", Uuid::new_v4());

    say(&app, &token, ch, "warm up").await;
    let mut first = StreamGroup::connect(&state.config.redis_url, &group_name)
        .await
        .expect("first replica");
    drain(&mut first).await;
    say(&app, &token, ch, "work").await;
    let held = read_without_ack(&mut first, ch)
        .await
        .expect("the first replica receives the event");

    let mut conn = state.redis.clone();
    let handled = without_table(
        &state,
        "channel_members",
        handle(
            &state,
            &state.notification_repo,
            &state.push_sender,
            &mut conn,
            &held.event,
        ),
    )
    .await;
    assert!(!handled, "nobody could be looked up");
    first.settle(&held, handled).await;
    assert_eq!(
        pending(&state, ws, &group_name).await,
        1,
        "an event nothing was done for stays pending"
    );
    assert!(notified(&state, member_id).await.is_empty());
    drop(first);

    let mut second = StreamGroup::connect(&state.config.redis_url, &group_name)
        .await
        .expect("second replica")
        .claim_min_idle(std::time::Duration::ZERO);
    let again = read_without_ack(&mut second, ch)
        .await
        .expect("the event comes back");
    assert_eq!(again.event.id, held.event.id);
    let handled = handle(
        &state,
        &state.notification_repo,
        &state.push_sender,
        &mut conn,
        &again.event,
    )
    .await;
    assert!(handled);
    second.settle(&again, handled).await;
    assert_eq!(pending(&state, ws, &group_name).await, 0);
    assert_eq!(notified(&state, member_id).await, ["keyword"]);
}
