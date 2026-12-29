use super::common::*;
use crate::huddle::models::NewSession;
use crate::huddle::repo::HuddleRepo;
use axum::http::StatusCode;
use serde_json::json;
use sqlx::PgPool;

#[test_macros::db_test(migrations = "../migrations")]
async fn ice_servers_returns_stun_for_member(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (user_id, _, token) = seed_and_login(&app, &state, "huddle-ice", false).await;
    let ws_id = seed_workspace(&state, user_id, "huddle-ws").await;

    let (status, body) = send(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{ws_id}/ice-servers"),
        Some(&token),
        None,
    )
    .await;

    assert_eq!(
        status,
        StatusCode::OK,
        "ice-servers should succeed: {body:?}"
    );
    let servers = body["ice_servers"]
        .as_array()
        .expect("ice_servers is an array");
    assert!(
        !servers.is_empty(),
        "STUN should always be returned: {body:?}"
    );
    assert!(
        servers
            .iter()
            .any(|s| s["urls"].as_array().is_some_and(|u| u
                .iter()
                .any(|url| url.as_str().is_some_and(|s| s.starts_with("stun:"))))),
        "a STUN entry should be present: {body:?}"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn ice_servers_forbidden_for_non_member(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "huddle-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "huddle-ws").await;
    let (_outsider_id, _, outsider_token) =
        seed_and_login(&app, &state, "huddle-outsider", false).await;

    let (status, _) = send(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{ws_id}/ice-servers"),
        Some(&outsider_token),
        None,
    )
    .await;

    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "non-member must be forbidden"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn start_huddle_happy_path(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (initiator_id, _, token) = seed_and_login(&app, &state, "huddle-init", false).await;
    let ws_id = seed_workspace(&state, initiator_id, "huddle-ws").await;
    let (partner_id, _, _) = seed_and_login(&app, &state, "huddle-partner", false).await;
    add_ws_member(&state, ws_id, partner_id, "member").await;

    let (status, body) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/huddles"),
        Some(&token),
        Some(json!({ "dm_partner_id": partner_id })),
    )
    .await;

    assert_eq!(
        status,
        StatusCode::OK,
        "start huddle should succeed: {body:?}"
    );
    assert!(
        body["huddle_id"].is_string(),
        "response should carry a huddle_id: {body:?}"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn start_huddle_partner_not_member_forbidden(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (initiator_id, _, token) = seed_and_login(&app, &state, "huddle-init", false).await;
    let ws_id = seed_workspace(&state, initiator_id, "huddle-ws").await;
    let (outsider_id, _, _) = seed_and_login(&app, &state, "huddle-outsider", false).await;

    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/huddles"),
        Some(&token),
        Some(json!({ "dm_partner_id": outsider_id })),
    )
    .await;

    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "starting a huddle with a non-member partner must be forbidden"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_guest_rings_only_somebody_they_could_message(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "huddle-guest-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Guest huddles").await;
    let (mate_id, _, _) = seed_and_login(&app, &state, "huddle-mate", false).await;
    add_ws_member(&state, ws_id, mate_id, "member").await;
    let (stranger_id, _, _) = seed_and_login(&app, &state, "huddle-stranger", false).await;
    add_ws_member(&state, ws_id, stranger_id, "member").await;
    let (guest_id, _, guest_token) = seed_and_login(&app, &state, "huddle-guest", false).await;
    add_ws_member(&state, ws_id, guest_id, "guest").await;

    let shared = seed_channel(&state, ws_id, owner_id, "guest-room", true).await;
    for member in [mate_id, guest_id] {
        state
            .workspace_service
            .repo
            .add_channel_member(
                shared,
                member,
                &crate::workspace::models::ChannelRole::Member,
            )
            .await
            .expect("add to the shared channel");
    }

    let path = format!("/api/v1/workspaces/{ws_id}/huddles");
    let start = |partner: uuid::Uuid| {
        send(
            &app,
            "POST",
            &path,
            Some(&guest_token),
            Some(json!({ "dm_partner_id": partner })),
        )
    };
    let (status, body) = start(mate_id).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "somebody they share a room with: {body:?}"
    );
    let (status, _) = start(stranger_id).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "somebody they do not");

    let huddle_id = body["huddle_id"].as_str().expect("huddle id");
    let mut conn = state.redis.clone();
    let _: () = redis::AsyncCommands::sadd(
        &mut conn,
        format!("huddle:{huddle_id}:members"),
        guest_id.to_string(),
    )
    .await
    .expect("join");
    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/huddles/{huddle_id}/invite"),
        Some(&guest_token),
        Some(json!({ "user_ids": [stranger_id] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let invited: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM huddle_invites WHERE huddle_id = $1 AND user_id = $2",
    )
    .bind(uuid::Uuid::parse_str(huddle_id).expect("uuid"))
    .bind(stranger_id)
    .fetch_one(&state.pool)
    .await
    .expect("count invites");
    assert_eq!(invited, 0, "nor invite them into a huddle");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn start_huddle_channel_happy_path(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "huddle-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "huddle-ws").await;
    let channel_id = seed_channel(&state, ws_id, owner_id, "huddle-room", false).await;

    let (status, body) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/huddles"),
        Some(&token),
        Some(json!({ "channel_id": channel_id })),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "channel huddle start: {body:?}");
    assert!(body["huddle_id"].is_string(), "carries huddle_id: {body:?}");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn start_channel_huddle_posts_system_message(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "huddle-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "huddle-ws").await;
    let channel_id = seed_channel(&state, ws_id, owner_id, "huddle-room", false).await;

    let (s1, start_body) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/huddles"),
        Some(&token),
        Some(json!({ "channel_id": channel_id })),
    )
    .await;
    assert_eq!(s1, StatusCode::OK, "start: {start_body:?}");
    let huddle_id = start_body["huddle_id"].as_str().unwrap();

    let (s2, msgs) = send(
        &app,
        "GET",
        &format!("/api/v1/channels/{channel_id}/messages"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(s2, StatusCode::OK, "list messages: {msgs:?}");
    let data = msgs["data"].as_array().expect("data array");
    let system = data
        .iter()
        .find(|m| m["metadata"]["kind"].as_str() == Some("huddle_started"))
        .expect("a huddle_started system message should be posted to the channel");
    assert_eq!(
        system["metadata"]["huddle_id"].as_str(),
        Some(huddle_id),
        "system message should reference the started huddle"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn start_huddle_channel_non_member_forbidden(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "huddle-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "huddle-ws").await;
    let channel_id = seed_channel(&state, ws_id, owner_id, "huddle-room", false).await;
    let (_outsider_id, _, outsider_token) =
        seed_and_login(&app, &state, "huddle-outsider", false).await;

    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/huddles"),
        Some(&outsider_token),
        Some(json!({ "channel_id": channel_id })),
    )
    .await;

    assert_eq!(status, StatusCode::FORBIDDEN, "non-member cannot start");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn start_huddle_rejects_ambiguous_or_missing_scope(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "huddle-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "huddle-ws").await;
    let channel_id = seed_channel(&state, ws_id, owner_id, "huddle-room", false).await;
    let (partner_id, _, _) = seed_and_login(&app, &state, "huddle-partner", false).await;
    add_ws_member(&state, ws_id, partner_id, "member").await;

    let uri = format!("/api/v1/workspaces/{ws_id}/huddles");

    let (no_scope, _) = send(&app, "POST", &uri, Some(&token), Some(json!({}))).await;
    assert_eq!(no_scope, StatusCode::BAD_REQUEST, "missing scope must 400");

    let (both, _) = send(
        &app,
        "POST",
        &uri,
        Some(&token),
        Some(json!({ "channel_id": channel_id, "dm_partner_id": partner_id })),
    )
    .await;
    assert_eq!(both, StatusCode::BAD_REQUEST, "ambiguous scope must 400");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn only_someone_in_an_open_huddle_can_invite_and_the_invite_is_recorded(pool: PgPool) {
    use redis::AsyncCommands;

    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "huddle-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "huddle-ws").await;
    let (partner_id, _, _) = seed_and_login(&app, &state, "huddle-partner", false).await;
    add_ws_member(&state, ws_id, partner_id, "member").await;
    let (third_id, _, _) = seed_and_login(&app, &state, "huddle-third", false).await;
    add_ws_member(&state, ws_id, third_id, "member").await;

    let (_, body) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/huddles"),
        Some(&token),
        Some(json!({ "dm_partner_id": partner_id })),
    )
    .await;
    let huddle_id: uuid::Uuid = body["huddle_id"].as_str().unwrap().parse().unwrap();
    let invite = |huddle: uuid::Uuid| {
        let app = app.clone();
        let token = token.clone();
        async move {
            send(
                &app,
                "POST",
                &format!("/api/v1/workspaces/{ws_id}/huddles/{huddle}/invite"),
                Some(&token),
                Some(json!({ "user_ids": [third_id] })),
            )
            .await
            .0
        }
    };

    assert_eq!(
        invite(uuid::Uuid::new_v4()).await,
        StatusCode::NOT_FOUND,
        "a huddle that does not exist cannot be invited to"
    );
    assert_eq!(
        invite(huddle_id).await,
        StatusCode::FORBIDDEN,
        "someone not in the huddle cannot invite to it"
    );

    let key = format!("huddle:{huddle_id}:members");
    let mut conn = state.redis.clone();
    let _: i64 = conn.sadd(&key, owner_id.to_string()).await.unwrap();
    assert_eq!(invite(huddle_id).await, StatusCode::OK);
    let recorded: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM huddle_invites WHERE huddle_id = $1 AND user_id = $2 AND invited_by = $3)",
    )
    .bind(huddle_id)
    .bind(third_id)
    .bind(owner_id)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert!(recorded, "the invite is what lets the invitee join");

    state.huddle_repo.end_session(huddle_id).await.unwrap();
    assert_eq!(
        invite(huddle_id).await,
        StatusCode::NOT_FOUND,
        "an ended huddle cannot be invited to"
    );
    let _: i64 = conn.del(&key).await.unwrap();
}

#[test_macros::db_test(migrations = "../migrations")]
async fn invite_to_huddle_non_member_forbidden(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "huddle-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "huddle-ws").await;
    let (target_id, _, _) = seed_and_login(&app, &state, "huddle-target", false).await;
    let (_outsider_id, _, outsider_token) =
        seed_and_login(&app, &state, "huddle-outsider", false).await;
    let huddle_id = uuid::Uuid::new_v4();

    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/huddles/{huddle_id}/invite"),
        Some(&outsider_token),
        Some(json!({ "user_ids": [target_id] })),
    )
    .await;

    assert_eq!(status, StatusCode::FORBIDDEN, "non-member cannot invite");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn huddle_history_lifecycle_tracks_participants_and_ends(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "huddle-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "huddle-ws").await;
    let (partner_id, _, _) = seed_and_login(&app, &state, "huddle-partner", false).await;
    add_ws_member(&state, ws_id, partner_id, "member").await;

    let (status, body) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/huddles"),
        Some(&token),
        Some(json!({ "dm_partner_id": partner_id })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "start: {body:?}");
    let huddle_id: uuid::Uuid = body["huddle_id"].as_str().unwrap().parse().unwrap();

    let repo = &state.huddle_repo;
    let now = chrono::Utc::now;
    assert!(repo.record_join(huddle_id, owner_id, now()).await.unwrap());
    assert!(repo
        .record_join(huddle_id, partner_id, now())
        .await
        .unwrap());

    assert!(repo.record_leave(huddle_id, owner_id, now()).await.unwrap());
    assert!(
        !repo.is_over(huddle_id).await.unwrap(),
        "one participant should remain active"
    );

    assert!(repo
        .record_leave(huddle_id, partner_id, now())
        .await
        .unwrap());
    assert!(
        repo.is_over(huddle_id).await.unwrap(),
        "no participants should remain active"
    );

    let ended = state.huddle_repo.end_session(huddle_id).await.unwrap();
    let ended = ended.expect("end_session returns the session on first end");
    assert!(ended.ended_at.is_some(), "ended_at should be set");
    assert_eq!(ended.dm_partner_id, Some(partner_id), "scope preserved");

    let second_end = state.huddle_repo.end_session(huddle_id).await.unwrap();
    assert!(
        second_end.is_none(),
        "ending an already-ended session is a no-op"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn active_huddles_lists_only_live_channel_huddles(pool: PgPool) {
    use redis::AsyncCommands;

    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "huddle-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "huddle-ws").await;
    let channel_id = seed_channel(&state, ws_id, owner_id, "huddle-room", false).await;

    let (_s0, body) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/huddles"),
        Some(&token),
        Some(json!({ "channel_id": channel_id })),
    )
    .await;
    let huddle_id = body["huddle_id"].as_str().unwrap().to_string();

    let (s1, empty) = send(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{ws_id}/active-huddles"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(s1, StatusCode::OK, "{empty:?}");
    assert_eq!(
        empty["data"].as_array().map(std::vec::Vec::len),
        Some(0),
        "a session with no live members must not be listed: {empty:?}"
    );

    let key = format!("huddle:{huddle_id}:members");
    let mut conn = state.redis.clone();
    let _: i64 = conn.sadd(&key, owner_id.to_string()).await.unwrap();

    let (s2, listed) = send(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{ws_id}/active-huddles"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(s2, StatusCode::OK, "{listed:?}");
    let data = listed["data"].as_array().expect("data array");
    assert!(
        data.iter()
            .any(|h| h["huddle_id"].as_str() == Some(huddle_id.as_str())
                && h["channel_id"].as_str() == Some(channel_id.to_string().as_str())),
        "a channel huddle with a live member must be listed: {listed:?}"
    );

    let (outsider_id, _, outsider_token) =
        seed_and_login(&app, &state, "huddle-outsider", false).await;
    add_ws_member(&state, ws_id, outsider_id, "member").await;
    let (s3, hidden) = send(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{ws_id}/active-huddles"),
        Some(&outsider_token),
        None,
    )
    .await;
    assert_eq!(s3, StatusCode::OK, "{hidden:?}");
    assert_eq!(
        hidden["data"].as_array().map(std::vec::Vec::len),
        Some(0),
        "a huddle in a channel the caller is not in must not be listed: {hidden:?}"
    );

    let _: i64 = conn.del(&key).await.unwrap();
}

/// Huddle membership is history — it is written to `huddle_participants` and
/// read back as a call log — so it now goes to the durable log with the other
/// history, which is what lets the consumer read it through a group with
/// acknowledgement instead of plain pub/sub.
#[sqlx::test(migrations = "../migrations")]
async fn a_huddle_join_is_written_to_the_durable_log(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "huddle-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Huddles").await;

    let mut conn = state.redis.clone();
    let stream = crate::messaging::publisher::workspace_stream(ws_id);
    let before: i64 = redis::cmd("XLEN")
        .arg(&stream)
        .query_async(&mut conn)
        .await
        .unwrap_or(0);

    state
        .publisher
        .publish_scoped(
            "huddle.member_joined",
            ws_id,
            serde_json::json!({ "huddle_id": uuid::Uuid::new_v4(), "user_id": owner_id }),
        )
        .await
        .expect("publish a join");

    let after: i64 = redis::cmd("XLEN")
        .arg(&stream)
        .query_async(&mut conn)
        .await
        .unwrap_or(0);
    assert_eq!(after, before + 1, "the join is in the log");

    // The signalling half stays ephemeral: replaying an ICE candidate minutes
    // later is worse than not replaying it.
    state
        .publisher
        .publish_scoped(
            "huddle.signal",
            ws_id,
            serde_json::json!({ "huddle_id": uuid::Uuid::new_v4() }),
        )
        .await
        .expect("publish signalling");

    let unchanged: i64 = redis::cmd("XLEN")
        .arg(&stream)
        .query_async(&mut conn)
        .await
        .unwrap_or(0);
    assert_eq!(unchanged, after, "and the signalling is not");
}

#[sqlx::test(migrations = "../migrations")]
async fn a_ring_delivered_twice_rings_once_and_a_stale_ring_not_at_all(pool: PgPool) {
    use crate::notifications::consumer::{notify_ring, RING_MAX_AGE};

    let (app, state) = app_and_state(pool).await;
    let (caller_id, _, _) = seed_and_login(&app, &state, "ring-caller", false).await;
    let (callee_id, _, _) = seed_and_login(&app, &state, "ring-callee", false).await;
    let ws = seed_workspace(&state, caller_id, "Ring WS").await;
    let huddle_id = uuid::Uuid::new_v4();
    let mut conn = state.redis.clone();

    let ring = shared_events::Event::new(
        "huddle.ring",
        serde_json::json!({
            "huddle_id": huddle_id,
            "workspace_id": ws,
            "from_user_id": caller_id,
            "to_user_id": callee_id,
        }),
    );

    notify_ring(
        &state,
        &state.notification_repo,
        &state.push_sender,
        &mut conn,
        &ring,
    )
    .await;
    notify_ring(
        &state,
        &state.notification_repo,
        &state.push_sender,
        &mut conn,
        &ring,
    )
    .await;

    let rows: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM notifications WHERE user_id = $1 AND data ->> 'huddle_id' = $2",
    )
    .bind(callee_id)
    .bind(huddle_id.to_string())
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert_eq!(rows, 1, "a redelivered ring is one notification, not two");

    let mut stale = shared_events::Event::new(
        "huddle.ring",
        serde_json::json!({
            "huddle_id": uuid::Uuid::new_v4(),
            "workspace_id": ws,
            "from_user_id": callee_id,
            "to_user_id": caller_id,
        }),
    );
    stale.timestamp -= RING_MAX_AGE + chrono::Duration::seconds(1);
    notify_ring(
        &state,
        &state.notification_repo,
        &state.push_sender,
        &mut conn,
        &stale,
    )
    .await;

    let stale_rows: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM notifications WHERE user_id = $1")
            .bind(caller_id)
            .fetch_one(&state.pool)
            .await
            .unwrap();
    assert_eq!(
        stale_rows, 0,
        "a ring older than the window is dropped, not rung late"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_paused_workspace_is_rung_quietly(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (caller, _, token) = seed_and_login(&app, &state, "quiet-caller", false).await;
    let (callee, _, _) = seed_and_login(&app, &state, "quiet-callee", false).await;
    let ws_id = seed_workspace(&state, caller, "Quiet ring").await;
    add_ws_member(&state, ws_id, callee, "member").await;
    let mut conn = state.redis.clone();

    let last_ring = |conn: &mut redis::aio::ConnectionManager| {
        let mut conn = conn.clone();
        async move {
            let entries: Vec<(String, Vec<String>)> = redis::cmd("XREVRANGE")
                .arg(crate::messaging::publisher::workspace_stream(ws_id))
                .arg("+")
                .arg("-")
                .arg("COUNT")
                .arg(1)
                .query_async(&mut conn)
                .await
                .expect("read the log");
            let event: serde_json::Value =
                serde_json::from_str(&entries[0].1[1]).expect("an event");
            assert_eq!(event["event_type"], "huddle.ring");
            event["payload"]["quiet"].clone()
        }
    };

    let path = format!("/api/v1/workspaces/{ws_id}/huddles");
    let start = || {
        send(
            &app,
            "POST",
            &path,
            Some(&token),
            Some(json!({ "dm_partner_id": callee })),
        )
    };

    let (status, _) = start().await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(last_ring(&mut conn).await, json!(false));

    state
        .notification_repo
        .set_dnd(
            ws_id,
            callee,
            Some(chrono::Utc::now() + chrono::Duration::hours(1)),
        )
        .await
        .expect("pause");
    let (status, _) = start().await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        last_ring(&mut conn).await,
        json!(true),
        "the gateway does not ring somebody who paused this workspace"
    );
}

async fn sfu_token(
    app: &axum::Router,
    token: &str,
    huddle_id: &str,
) -> (StatusCode, serde_json::Value) {
    send(
        app,
        "POST",
        &format!("/api/v1/huddles/{huddle_id}/sfu-token"),
        Some(token),
        None,
    )
    .await
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_member_gets_a_token_for_the_huddles_room_and_nobody_else_does(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner) = seed_and_login(&app, &state, "sfu-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "sfu-ws").await;
    let channel_id = seed_channel(&state, ws_id, owner_id, "all-hands", false).await;
    let (member_id, _, member) = seed_and_login(&app, &state, "sfu-member", false).await;
    add_ws_member(&state, ws_id, member_id, "member").await;
    let (guest_id, _, guest) = seed_and_login(&app, &state, "sfu-guest", false).await;
    add_ws_member(&state, ws_id, guest_id, "guest").await;
    let (_, _, outsider) = seed_and_login(&app, &state, "sfu-outsider", false).await;

    let (_, body) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/huddles"),
        Some(&owner),
        Some(json!({ "channel_id": channel_id })),
    )
    .await;
    let huddle_id = body["huddle_id"].as_str().expect("huddle_id").to_string();
    let room = format!("huddle-{huddle_id}");

    let (status, body) = sfu_token(&app, &owner, &huddle_id).await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    assert_eq!(body["url"], "wss://sfu.example.com");
    assert_eq!(body["room"], room.as_str());
    let mut validation = jsonwebtoken::Validation::new(jsonwebtoken::Algorithm::HS256);
    validation.set_issuer(&["APItest"]);
    let claims = jsonwebtoken::decode::<serde_json::Value>(
        body["token"].as_str().expect("token"),
        &jsonwebtoken::DecodingKey::from_secret("t".repeat(32).as_bytes()).expect("key"),
        &validation,
    )
    .expect("signed with LIVEKIT_API_SECRET")
    .claims;
    assert_eq!(claims["sub"], owner_id.to_string());
    assert_eq!(claims["video"]["room"], room.as_str());
    assert_eq!(claims["video"]["roomJoin"], true);

    let recorded: Option<String> =
        sqlx::query_scalar("SELECT livekit_room FROM huddle_sessions WHERE id = $1::uuid")
            .bind(&huddle_id)
            .fetch_one(&state.pool)
            .await
            .expect("session");
    assert_eq!(recorded.as_deref(), Some(room.as_str()));

    for (who, token) in [
        ("member outside the channel", &member),
        ("guest", &guest),
        ("outsider", &outsider),
    ] {
        let (status, body) = sfu_token(&app, token, &huddle_id).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{who}: {body:?}");
    }

    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/channels/{channel_id}/members"),
        Some(&owner),
        Some(json!({ "user_id": member_id })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = sfu_token(&app, &member, &huddle_id).await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    assert_eq!(body["room"], room.as_str());

    state
        .huddle_repo
        .end_session(huddle_id.parse().expect("uuid"))
        .await
        .expect("end");
    let (status, _) = sfu_token(&app, &owner, &huddle_id).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "an ended huddle has no room to join"
    );
}

async fn seed_session(
    state: &crate::state::AppState,
    ws_id: uuid::Uuid,
    channel_id: uuid::Uuid,
    started_by: uuid::Uuid,
) -> uuid::Uuid {
    let huddle_id = uuid::Uuid::new_v4();
    let mut tx = state.pool.begin().await.expect("begin");
    let message = state
        .message_repo
        .create_system_message_in(
            &mut tx,
            channel_id,
            started_by,
            "started a huddle",
            json!({ "kind": "huddle_started", "huddle_id": huddle_id }),
        )
        .await
        .expect("message");
    HuddleRepo::start_session_in(
        &mut tx,
        NewSession {
            id: huddle_id,
            workspace_id: ws_id,
            channel_id: Some(channel_id),
            dm_partner_id: None,
            initiated_by: started_by,
            message_id: message.id,
        },
    )
    .await
    .expect("session");
    tx.commit().await.expect("commit");
    huddle_id
}

async fn huddle_rows(pool: &PgPool) -> (i64, i64, i64) {
    sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM huddle_sessions),
                (SELECT COUNT(*) FROM channels),
                (SELECT COUNT(*) FROM messages)",
    )
    .fetch_one(pool)
    .await
    .expect("count")
}

#[test_macros::db_test(migrations = "../migrations")]
async fn nobody_gets_a_token_when_calls_are_off(pool: PgPool) {
    let (app, state) = app_and_state_with(pool, without_livekit()).await;
    let (owner_id, _, owner) = seed_and_login(&app, &state, "nosfu-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "nosfu-ws").await;
    let channel_id = seed_channel(&state, ws_id, owner_id, "small-call", false).await;
    let huddle_id = seed_session(&state, ws_id, channel_id, owner_id).await;

    let (status, body) = sfu_token(&app, &owner, &huddle_id.to_string()).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body:?}");
    assert_eq!(body["error"], "Calls are off on this server");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_huddle_cannot_be_started_when_calls_are_off(pool: PgPool) {
    let (app, state) = app_and_state_with(pool, without_livekit()).await;
    let (owner_id, _, owner) = seed_and_login(&app, &state, "off-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "off-ws").await;
    let channel_id = seed_channel(&state, ws_id, owner_id, "off-room", false).await;
    let (partner_id, _, _) = seed_and_login(&app, &state, "off-partner", false).await;
    add_ws_member(&state, ws_id, partner_id, "member").await;
    let (_, _, outsider) = seed_and_login(&app, &state, "off-outsider", false).await;
    let path = format!("/api/v1/workspaces/{ws_id}/huddles");
    let before = huddle_rows(&state.pool).await;

    for target in [
        json!({ "channel_id": channel_id }),
        json!({ "dm_partner_id": partner_id }),
    ] {
        let (status, body) = send(&app, "POST", &path, Some(&owner), Some(target.clone())).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{target}: {body:?}");
        assert_eq!(body["error"], "Calls are off on this server");

        let (status, body) = send(&app, "POST", &path, Some(&outsider), Some(target.clone())).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{target}: {body:?}");
    }

    assert_eq!(
        huddle_rows(&state.pool).await,
        before,
        "no session, conversation or message is left behind"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn nobody_can_be_invited_when_calls_are_off(pool: PgPool) {
    let (app, state) = app_and_state_with(pool, without_livekit()).await;
    let (owner_id, _, owner) = seed_and_login(&app, &state, "noinvite-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "noinvite-ws").await;
    let channel_id = seed_channel(&state, ws_id, owner_id, "noinvite-room", false).await;
    let (partner_id, _, _) = seed_and_login(&app, &state, "noinvite-partner", false).await;
    add_ws_member(&state, ws_id, partner_id, "member").await;
    let (_, _, outsider) = seed_and_login(&app, &state, "noinvite-outsider", false).await;
    let huddle_id = seed_session(&state, ws_id, channel_id, owner_id).await;
    let mut conn = state.redis.clone();
    let _: () = redis::AsyncCommands::sadd(
        &mut conn,
        format!("huddle:{huddle_id}:members"),
        owner_id.to_string(),
    )
    .await
    .expect("join");
    let path = format!("/api/v1/workspaces/{ws_id}/huddles/{huddle_id}/invite");
    let invitees = json!({ "user_ids": [partner_id] });

    let (status, body) = send(&app, "POST", &path, Some(&owner), Some(invitees.clone())).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body:?}");
    assert_eq!(body["error"], "Calls are off on this server");

    let (status, body) = send(&app, "POST", &path, Some(&outsider), Some(invitees)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body:?}");

    let invited: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM huddle_invites WHERE huddle_id = $1")
            .bind(huddle_id)
            .fetch_one(&state.pool)
            .await
            .expect("count invites");
    assert_eq!(invited, 0);
}

type Announced = std::pin::Pin<Box<dyn futures_util::Stream<Item = redis::Msg> + Send>>;

async fn listening_for_huddles(state: &crate::state::AppState) -> Announced {
    let mut pubsub = redis::Client::open(state.config.redis_url.as_str())
        .expect("redis url")
        .get_async_pubsub()
        .await
        .expect("pubsub");
    pubsub.subscribe("events:huddle").await.expect("subscribe");
    Box::pin(pubsub.into_on_message())
}

async fn hears_it_ended(announced: &mut Announced, huddle_id: uuid::Uuid) -> serde_json::Value {
    use futures_util::StreamExt;

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let next = tokio::time::timeout_at(deadline, announced.next())
            .await
            .expect("huddle.ended is announced")
            .expect("an open subscription");
        let ended = next
            .get_payload::<String>()
            .ok()
            .and_then(|raw| serde_json::from_str::<shared_events::Event>(&raw).ok())
            .filter(|event| {
                event.event_type == "huddle.ended" && event.payload["huddle_id"] == json!(huddle_id)
            });
        if let Some(event) = ended {
            return event.payload;
        }
    }
}

struct Call {
    ws_id: uuid::Uuid,
    caller_id: uuid::Uuid,
    caller: String,
    callee_id: uuid::Uuid,
    callee: String,
    huddle_id: uuid::Uuid,
    root: uuid::Uuid,
}

async fn unanswered_call(app: &axum::Router, state: &crate::state::AppState, name: &str) -> Call {
    let (caller_id, _, caller) = seed_and_login(app, state, &format!("{name}-caller"), false).await;
    let (callee_id, _, callee) = seed_and_login(app, state, &format!("{name}-callee"), false).await;
    let ws_id = seed_workspace(state, caller_id, name).await;
    add_ws_member(state, ws_id, callee_id, "member").await;
    let (status, body) = send(
        app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/huddles"),
        Some(&caller),
        Some(json!({ "dm_partner_id": callee_id })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "start: {body:?}");
    let id = |key: &str| body[key].as_str().expect(key).parse().expect("uuid");
    Call {
        ws_id,
        caller_id,
        caller,
        callee_id,
        callee,
        huddle_id: id("huddle_id"),
        root: id("message_id"),
    }
}

async fn nobody_came_for(
    state: &crate::state::AppState,
    huddle_id: uuid::Uuid,
    how_long: std::time::Duration,
) {
    sqlx::query(
        "UPDATE huddle_sessions SET started_at = NOW() - make_interval(secs => $2) WHERE id = $1",
    )
    .bind(huddle_id)
    .bind(how_long.as_secs_f64())
    .execute(&state.pool)
    .await
    .expect("age the huddle");
}

async fn is_ended(state: &crate::state::AppState, huddle_id: uuid::Uuid) -> bool {
    sqlx::query_scalar("SELECT ended_at IS NOT NULL FROM huddle_sessions WHERE id = $1")
        .bind(huddle_id)
        .fetch_one(&state.pool)
        .await
        .expect("session")
}

async fn summary(state: &crate::state::AppState, root: uuid::Uuid) -> serde_json::Value {
    sqlx::query_scalar("SELECT metadata FROM messages WHERE id = $1")
        .bind(root)
        .fetch_one(&state.pool)
        .await
        .expect("root")
}

async fn summaries_sent(state: &crate::state::AppState, root: uuid::Uuid) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM event_outbox
          WHERE event_type = 'message.updated' AND payload->>'id' = $1",
    )
    .bind(root.to_string())
    .fetch_one(&state.pool)
    .await
    .expect("outbox")
}

fn joined(huddle_id: uuid::Uuid, user_id: uuid::Uuid) -> shared_events::Event {
    shared_events::Event::new(
        "huddle.member_joined",
        json!({ "huddle_id": huddle_id, "user_id": user_id }),
    )
}

async fn still_in_the_outbox(
    state: &crate::state::AppState,
    ws_id: uuid::Uuid,
    event: &shared_events::Event,
) {
    sqlx::query(
        "INSERT INTO event_outbox (event_id, event_type, workspace_id, payload, created_at)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(event.id)
    .bind(&event.event_type)
    .bind(ws_id)
    .bind(&event.payload)
    .bind(event.timestamp)
    .execute(&state.pool)
    .await
    .expect("stage the event");
}

async fn cancel(
    app: &axum::Router,
    token: Option<&str>,
    ws_id: uuid::Uuid,
    huddle_id: uuid::Uuid,
) -> (StatusCode, serde_json::Value) {
    send(
        app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/huddles/{huddle_id}/cancel"),
        token,
        None,
    )
    .await
}

const LONGER_THAN_ANYBODY_TAKES_TO_JOIN: std::time::Duration =
    std::time::Duration::from_secs(crate::huddle::expiry::JOIN_GRACE.as_secs() + 1);

#[test_macros::db_test(migrations = "../migrations")]
async fn the_worker_ends_a_huddle_nobody_joined_and_says_so_once(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let call = unanswered_call(&app, &state, "unjoined").await;
    let mut announced = listening_for_huddles(&state).await;

    crate::huddle::expiry::run(&state).await;
    assert!(
        !is_ended(&state, call.huddle_id).await,
        "the caller may still be answering the microphone prompt"
    );

    nobody_came_for(&state, call.huddle_id, LONGER_THAN_ANYBODY_TAKES_TO_JOIN).await;
    crate::huddle::expiry::run(&state).await;
    assert!(is_ended(&state, call.huddle_id).await);

    let ended = hears_it_ended(&mut announced, call.huddle_id).await;
    assert_eq!(ended["workspace_id"], json!(call.ws_id));
    assert_eq!(ended["initiator_id"], json!(call.caller_id));
    assert_eq!(
        ended["dm_partner_id"],
        json!(call.callee_id),
        "the gateway stops the ring of the person who was called"
    );

    let metadata = summary(&state, call.root).await;
    assert!(metadata["ended_at"].is_string(), "{metadata}");
    assert_eq!(metadata["participant_ids"], json!([]));

    crate::huddle::expiry::run(&state).await;
    assert_eq!(
        summaries_sent(&state, call.root).await,
        1,
        "the message is written once"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn the_worker_leaves_a_huddle_whose_first_join_is_still_on_its_way(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let call = unanswered_call(&app, &state, "late-join").await;
    nobody_came_for(&state, call.huddle_id, LONGER_THAN_ANYBODY_TAKES_TO_JOIN).await;

    let join = joined(call.huddle_id, call.caller_id);
    still_in_the_outbox(&state, call.ws_id, &join).await;
    crate::huddle::expiry::run(&state).await;
    assert!(
        !is_ended(&state, call.huddle_id).await,
        "the join is in the outbox and the record has not heard of it yet"
    );

    crate::huddle::consumer::handle(&state, &join)
        .await
        .expect("join");
    crate::huddle::expiry::run(&state).await;
    assert!(
        !is_ended(&state, call.huddle_id).await,
        "the caller is in the huddle"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn the_worker_leaves_a_huddle_while_somebody_is_in_its_room(pool: PgPool) {
    use redis::AsyncCommands;

    let (app, state) = app_and_state(pool).await;
    let call = unanswered_call(&app, &state, "in-the-room").await;
    nobody_came_for(&state, call.huddle_id, LONGER_THAN_ANYBODY_TAKES_TO_JOIN).await;

    let room = format!("huddle:{}:members", call.huddle_id);
    let mut conn = state.redis.clone();
    let _: i64 = conn
        .sadd(&room, call.caller_id.to_string())
        .await
        .expect("join the room");
    crate::huddle::expiry::run(&state).await;
    assert!(
        !is_ended(&state, call.huddle_id).await,
        "the gateway let somebody in whose join the record does not have yet"
    );

    let _: i64 = conn.del(&room).await.expect("empty the room");
    crate::huddle::expiry::run(&state).await;
    assert!(is_ended(&state, call.huddle_id).await);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn whoever_started_a_huddle_nobody_joined_can_cancel_it(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let call = unanswered_call(&app, &state, "cancelled").await;
    let mut announced = listening_for_huddles(&state).await;

    let (status, body) = cancel(&app, Some(&call.caller), call.ws_id, call.huddle_id).await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    assert_eq!(body["status"], "ended");
    assert!(is_ended(&state, call.huddle_id).await);

    let ended = hears_it_ended(&mut announced, call.huddle_id).await;
    assert_eq!(
        ended["dm_partner_id"],
        json!(call.callee_id),
        "the person who was called stops ringing at once"
    );
    let metadata = summary(&state, call.root).await;
    assert!(metadata["ended_at"].is_string(), "{metadata}");
    assert_eq!(metadata["participant_ids"], json!([]));

    let (status, body) = cancel(&app, Some(&call.caller), call.ws_id, call.huddle_id).await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    assert_eq!(
        body["status"], "ended",
        "cancelling again says the same thing"
    );
    assert_eq!(summaries_sent(&state, call.root).await, 1);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn cancelling_leaves_a_huddle_somebody_is_in_or_on_their_way_into(pool: PgPool) {
    use redis::AsyncCommands;

    let (app, state) = app_and_state(pool).await;

    let answered = unanswered_call(&app, &state, "answered").await;
    crate::huddle::consumer::handle(&state, &joined(answered.huddle_id, answered.callee_id))
        .await
        .expect("join");

    let arriving = unanswered_call(&app, &state, "arriving").await;
    still_in_the_outbox(
        &state,
        arriving.ws_id,
        &joined(arriving.huddle_id, arriving.callee_id),
    )
    .await;

    let let_in = unanswered_call(&app, &state, "let-in").await;
    let room = format!("huddle:{}:members", let_in.huddle_id);
    let mut conn = state.redis.clone();
    let _: i64 = conn
        .sadd(&room, let_in.callee_id.to_string())
        .await
        .expect("join the room");

    for (why, call) in [
        ("the callee is in it", &answered),
        ("the callee's join is in the outbox", &arriving),
        ("the gateway let the callee in", &let_in),
    ] {
        let (status, body) = cancel(&app, Some(&call.caller), call.ws_id, call.huddle_id).await;
        assert_eq!(status, StatusCode::OK, "{why}: {body:?}");
        assert_eq!(body["status"], "active", "{why}");
        assert!(!is_ended(&state, call.huddle_id).await, "{why}");
    }

    let _: i64 = conn.del(&room).await.expect("empty the room");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn only_the_person_who_started_a_huddle_can_cancel_it(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let call = unanswered_call(&app, &state, "not-yours").await;
    let (_, _, outsider) = seed_and_login(&app, &state, "not-yours-outsider", false).await;
    let elsewhere = seed_workspace(&state, call.caller_id, "Elsewhere").await;

    let (status, _) = cancel(&app, Some(&call.callee), call.ws_id, call.huddle_id).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "the person who was called cannot end it under the caller"
    );
    let (status, _) = cancel(&app, Some(&outsider), call.ws_id, call.huddle_id).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "nor can somebody outside");
    let (status, _) = cancel(&app, None, call.ws_id, call.huddle_id).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = cancel(&app, Some(&call.caller), elsewhere, call.huddle_id).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "a huddle is cancelled in its own workspace"
    );
    let (status, _) = cancel(&app, Some(&call.caller), call.ws_id, uuid::Uuid::new_v4()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    assert!(!is_ended(&state, call.huddle_id).await);
}
