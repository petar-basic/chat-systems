use std::time::Duration;

use futures_util::StreamExt;
use serde_json::json;
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

use super::common::*;

fn inbound() -> crate::ws_handler::InboundState {
    crate::ws_handler::InboundState::new()
}

async fn collect_on(channel: &'static str, huddle_id: Uuid, window: Duration) -> Vec<Value> {
    let url = std::env::var("REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:6379".into());
    let client = redis::Client::open(url).expect("redis client");
    let mut pubsub = client.get_async_pubsub().await.expect("pubsub");
    pubsub.subscribe(channel).await.expect("subscribe");
    let mut stream = pubsub.into_on_message();

    let deadline = tokio::time::Instant::now() + window;
    let mut out = Vec::new();
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        match tokio::time::timeout(remaining, stream.next()).await {
            Ok(Some(msg)) => {
                let Ok(payload) = msg.get_payload::<String>() else {
                    continue;
                };
                let Ok(env) = serde_json::from_str::<Value>(&payload) else {
                    continue;
                };
                let matches = env
                    .get("payload")
                    .and_then(|p| p.get("huddle_id"))
                    .and_then(|v| v.as_str())
                    == Some(&huddle_id.to_string());
                if matches {
                    out.push(env);
                }
            }
            _ => break,
        }
    }
    out
}

fn has_event(events: &[Value], event_type: &str) -> bool {
    events
        .iter()
        .any(|e| e.get("event_type").and_then(|t| t.as_str()) == Some(event_type))
}

#[test_macros::db_test(migrations = "../migrations")]
async fn huddle_mute_routes_to_signal_channel_not_lifecycle(pool: PgPool) {
    let cm = manager(pool).await;
    let a = seed_user(cm.db()).await;
    let b = seed_user(cm.db()).await;
    let huddle = Uuid::new_v4();

    cm.huddle_redis_join(huddle, a).await;
    cm.huddle_redis_join(huddle, b).await;

    let (conn_a, _rx) = fake_conn(&cm, a);

    let signal = tokio::spawn(collect_on(
        "events:huddle-signal",
        huddle,
        Duration::from_millis(300),
    ));
    let lifecycle = tokio::spawn(collect_on(
        "events:huddle",
        huddle,
        Duration::from_millis(300),
    ));
    settle().await;

    let mute = json!({ "type": "huddle.mute", "huddle_id": huddle, "audio_muted": true });
    send(&cm, &conn_a, a, mute).await;

    let on_signal = signal.await.expect("signal task");
    let on_lifecycle = lifecycle.await.expect("lifecycle task");

    assert!(
        has_event(&on_signal, "huddle.mute"),
        "mute must publish to events:huddle-signal, got: {on_signal:?}"
    );
    assert!(
        !has_event(&on_lifecycle, "huddle.mute"),
        "mute must NOT publish to events:huddle (API consumers skip signaling), got: {on_lifecycle:?}"
    );

    empty(&cm, huddle).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn huddle_member_joined_routes_to_lifecycle_channel(pool: PgPool) {
    let cm = manager(pool).await;
    let a = seed_user(cm.db()).await;
    let ws = seed_workspace(cm.db(), a).await;
    add_ws_member(cm.db(), ws, a).await;
    let b = seed_user(cm.db()).await;
    add_ws_member(cm.db(), ws, b).await;
    let huddle = seed_huddle(cm.db(), ws, None, a, Some(b)).await;

    let (conn_a, _rx) = fake_conn(&cm, a);

    let lifecycle = tokio::spawn(collect_on(
        "events:huddle",
        huddle,
        Duration::from_millis(300),
    ));
    let signal = tokio::spawn(collect_on(
        "events:huddle-signal",
        huddle,
        Duration::from_millis(300),
    ));
    settle().await;

    let join = json!({ "type": "huddle.join", "huddle_id": huddle }).to_string();
    crate::ws_handler::handle_client_message(&join, &conn_a, a, &cm, &mut inbound()).await;

    let on_lifecycle = lifecycle.await.expect("lifecycle task");
    let on_signal = signal.await.expect("signal task");

    assert!(
        has_event(&on_lifecycle, "huddle.member_joined"),
        "member_joined must publish to events:huddle, got: {on_lifecycle:?}"
    );
    assert!(
        !has_event(&on_signal, "huddle.member_joined"),
        "member_joined must NOT publish to events:huddle-signal, got: {on_signal:?}"
    );

    empty(&cm, huddle).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn huddle_member_joined_broadcasts_to_huddle_subscribers(pool: PgPool) {
    let cm = manager(pool).await;
    let member = Uuid::new_v4();
    let huddle = Uuid::new_v4();

    let (conn_id, mut rx) = fake_conn(&cm, member);
    cm.join_huddle(&conn_id, huddle);

    let payload = json!({
        "huddle_id": huddle.to_string(),
        "user_id": Uuid::new_v4().to_string(),
    });
    crate::event_consumer::handle_event("huddle.member_joined", &payload, &cm).await;

    let frame = next_json(&mut rx).expect("huddle subscriber should receive a frame");
    assert_eq!(
        frame.get("type").and_then(|t| t.as_str()),
        Some("huddle.member_joined")
    );
    assert_eq!(
        frame.get("huddle_id").and_then(|v| v.as_str()),
        Some(huddle.to_string().as_str())
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn huddle_camera_broadcasts_to_huddle_subscribers(pool: PgPool) {
    let cm = manager(pool).await;
    let member = Uuid::new_v4();
    let huddle = Uuid::new_v4();

    let (conn_id, mut rx) = fake_conn(&cm, member);
    cm.join_huddle(&conn_id, huddle);

    let payload = json!({
        "huddle_id": huddle.to_string(),
        "user_id": Uuid::new_v4().to_string(),
        "camera_on": true,
    });
    crate::event_consumer::handle_event("huddle.camera", &payload, &cm).await;

    let frame = next_json(&mut rx).expect("huddle subscriber should receive a frame");
    assert_eq!(
        frame.get("type").and_then(|t| t.as_str()),
        Some("huddle.camera")
    );
    assert_eq!(
        frame.get("camera_on").and_then(serde_json::Value::as_bool),
        Some(true)
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn huddle_ring_relayed_only_to_target(pool: PgPool) {
    let cm = manager(pool).await;
    let from = Uuid::new_v4();
    let to = Uuid::new_v4();
    let other = Uuid::new_v4();
    let huddle = Uuid::new_v4();

    let (_conn_to, mut rx_to) = fake_conn(&cm, to);
    let (_conn_other, mut rx_other) = fake_conn(&cm, other);

    let payload = json!({
        "huddle_id": huddle.to_string(),
        "workspace_id": Uuid::new_v4().to_string(),
        "from_user_id": from.to_string(),
        "to_user_id": to.to_string(),
    });
    crate::event_consumer::handle_event("huddle.ring", &payload, &cm).await;

    let to_frame = next_json(&mut rx_to).expect("target should receive the ring");
    assert_eq!(
        to_frame.get("type").and_then(|t| t.as_str()),
        Some("huddle.ring")
    );
    assert_eq!(
        to_frame.get("from_user_id").and_then(|v| v.as_str()),
        Some(from.to_string().as_str())
    );
    assert!(
        drain_json(&mut rx_other).is_empty(),
        "a non-target user must not receive the directed ring"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_quiet_ring_is_not_rung(pool: PgPool) {
    let cm = manager(pool).await;
    let to = Uuid::new_v4();
    let (_conn, mut rx) = fake_conn(&cm, to);
    let ring = |quiet: bool| {
        json!({
            "huddle_id": Uuid::new_v4().to_string(),
            "workspace_id": Uuid::new_v4().to_string(),
            "from_user_id": Uuid::new_v4().to_string(),
            "to_user_id": to.to_string(),
            "quiet": quiet,
        })
    };

    crate::event_consumer::handle_event("huddle.ring", &ring(true), &cm).await;
    assert!(drain_json(&mut rx).is_empty(), "paused: no ring");

    crate::event_consumer::handle_event("huddle.ring", &ring(false), &cm).await;
    let frame = next_json(&mut rx).expect("not paused: it rings");
    assert_eq!(frame["type"], "huddle.ring");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn huddle_join_member_returns_snapshot_with_self(pool: PgPool) {
    let cm = manager(pool).await;
    let a = seed_user(cm.db()).await;
    let ws = seed_workspace(cm.db(), a).await;
    add_ws_member(cm.db(), ws, a).await;
    let b = seed_user(cm.db()).await;
    add_ws_member(cm.db(), ws, b).await;

    let huddle = seed_huddle(cm.db(), ws, None, a, Some(b)).await;
    let (conn_id, mut rx) = fake_conn(&cm, a);

    let text = json!({ "type": "huddle.join", "huddle_id": huddle }).to_string();
    crate::ws_handler::handle_client_message(&text, &conn_id, a, &cm, &mut inbound()).await;

    let frames = drain_json(&mut rx);
    let snapshot = frames
        .iter()
        .find(|f| f.get("type").and_then(|v| v.as_str()) == Some("huddle.members"))
        .expect("member join should return a huddle.members snapshot");
    let ids = snapshot
        .get("user_ids")
        .and_then(|v| v.as_array())
        .expect("snapshot has user_ids array");
    assert!(
        ids.iter()
            .any(|u| u.as_str() == Some(a.to_string().as_str())),
        "snapshot should include the joining user, got: {ids:?}"
    );

    empty(&cm, huddle).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn huddle_join_non_member_denied_no_snapshot(pool: PgPool) {
    let cm = manager(pool).await;
    let owner = seed_user(cm.db()).await;
    let ws = seed_workspace(cm.db(), owner).await;
    add_ws_member(cm.db(), ws, owner).await;
    let outsider = seed_user(cm.db()).await;

    let huddle = seed_huddle(cm.db(), ws, None, owner, Some(outsider)).await;
    let (conn_id, mut rx) = fake_conn(&cm, outsider);

    let text = json!({ "type": "huddle.join", "huddle_id": huddle }).to_string();
    crate::ws_handler::handle_client_message(&text, &conn_id, outsider, &cm, &mut inbound()).await;

    let frames = drain_json(&mut rx);
    assert!(
        !frames
            .iter()
            .any(|f| f.get("type").and_then(|v| v.as_str()) == Some("huddle.members")),
        "non-member huddle.join must NOT return a snapshot, got: {frames:?}"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn full_huddle_turns_away_the_next_person_but_not_a_member(pool: PgPool) {
    let limit = 2;
    let cm = manager_with_huddle_limit(pool, limit).await;
    let (first, ws, ch) = seed_member_in_channel(cm.db()).await;
    let huddle = seed_huddle(cm.db(), ws, Some(ch), first, None).await;

    cm.huddle_redis_join(huddle, first).await;
    for _ in 1..limit {
        let member = seed_user(cm.db()).await;
        cm.huddle_redis_join(huddle, member).await;
    }

    let late = channel_member(cm.db(), ws, ch).await;
    let (late_conn, mut late_rx) = fake_conn(&cm, late);
    let join = json!({ "type": "huddle.join", "huddle_id": huddle }).to_string();

    let lifecycle = tokio::spawn(collect_on(
        "events:huddle",
        huddle,
        Duration::from_millis(300),
    ));
    settle().await;

    crate::ws_handler::handle_client_message(&join, &late_conn, late, &cm, &mut inbound()).await;
    let leave = json!({ "type": "huddle.leave", "huddle_id": huddle }).to_string();
    crate::ws_handler::handle_client_message(&leave, &late_conn, late, &cm, &mut inbound()).await;

    let frames = drain_json(&mut late_rx);
    let full = frames
        .iter()
        .find(|f| f.get("type").and_then(|v| v.as_str()) == Some("huddle.full"))
        .unwrap_or_else(|| {
            panic!("the third person should be told the huddle is full, got: {frames:?}")
        });
    assert_eq!(
        full.get("limit").and_then(|v| v.as_u64()),
        Some(limit as u64)
    );
    assert!(!cm.huddle_redis_is_member(huddle, late).await);
    assert_eq!(cm.huddle_redis_members(huddle).await.len(), limit);

    let events = lifecycle.await.expect("lifecycle task");
    assert!(
        !has_event(&events, "huddle.member_joined") && !has_event(&events, "huddle.member_left"),
        "a person turned away must not appear to join or leave, got: {events:?}"
    );
    assert!(
        staged(cm.db(), huddle).await.is_empty(),
        "a person turned away is not in the outbox either"
    );

    let (first_conn, mut first_rx) = fake_conn(&cm, first);
    crate::ws_handler::handle_client_message(&join, &first_conn, first, &cm, &mut inbound()).await;
    let frames = drain_json(&mut first_rx);
    assert!(
        frames
            .iter()
            .any(|f| f.get("type").and_then(|v| v.as_str()) == Some("huddle.members")),
        "a member rejoining a full huddle keeps their place, got: {frames:?}"
    );

    empty(&cm, huddle).await;
}

async fn joined(
    cm: &std::sync::Arc<crate::connection_manager::ConnectionManager>,
    huddle: Uuid,
    user: Uuid,
    extra: Value,
) -> bool {
    let (conn_id, mut rx) = fake_conn(cm, user);
    let mut msg = json!({ "type": "huddle.join", "huddle_id": huddle });
    if let (Some(m), Some(e)) = (msg.as_object_mut(), extra.as_object()) {
        m.extend(e.clone());
    }
    crate::ws_handler::handle_client_message(&msg.to_string(), &conn_id, user, cm, &mut inbound())
        .await;
    let got = drain_json(&mut rx)
        .iter()
        .any(|f| f.get("type").and_then(|v| v.as_str()) == Some("huddle.members"));
    empty(cm, huddle).await;
    got
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_channel_the_joiner_belongs_to_does_not_open_another_huddle(pool: PgPool) {
    let cm = manager(pool).await;
    let (owner, ws, private) = seed_member_in_channel(cm.db()).await;
    let huddle = seed_huddle(cm.db(), ws, Some(private), owner, None).await;

    let intruder = seed_user(cm.db()).await;
    add_ws_member(cm.db(), ws, intruder).await;
    let own = seed_channel(cm.db(), ws, intruder).await;
    add_ch_member(cm.db(), own, intruder).await;

    assert!(!joined(&cm, huddle, intruder, json!({ "channel_id": own })).await);
    assert!(
        !joined(
            &cm,
            huddle,
            intruder,
            json!({ "workspace_id": ws, "dm_partner_id": owner })
        )
        .await
    );
    assert!(joined(&cm, huddle, owner, json!({})).await);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_dm_huddle_admits_its_two_people_and_whoever_they_invite(pool: PgPool) {
    let cm = manager(pool).await;
    let a = seed_user(cm.db()).await;
    let ws = seed_workspace(cm.db(), a).await;
    add_ws_member(cm.db(), ws, a).await;
    let b = seed_user(cm.db()).await;
    add_ws_member(cm.db(), ws, b).await;
    let third = seed_user(cm.db()).await;
    add_ws_member(cm.db(), ws, third).await;
    let huddle = seed_huddle(cm.db(), ws, None, a, Some(b)).await;

    assert!(joined(&cm, huddle, b, json!({})).await);
    assert!(!joined(&cm, huddle, third, json!({})).await);

    invite_to_huddle(cm.db(), huddle, third, a).await;
    assert!(joined(&cm, huddle, third, json!({})).await);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn an_ended_huddle_admits_nobody(pool: PgPool) {
    let cm = manager(pool).await;
    let (owner, ws, ch) = seed_member_in_channel(cm.db()).await;
    let huddle = seed_huddle(cm.db(), ws, Some(ch), owner, None).await;
    sqlx::query("UPDATE huddle_sessions SET ended_at = NOW() WHERE id = $1")
        .bind(huddle)
        .execute(cm.db())
        .await
        .expect("end huddle");

    assert!(!joined(&cm, huddle, owner, json!({})).await);
}

async fn join_frames(
    cm: &std::sync::Arc<crate::connection_manager::ConnectionManager>,
    huddle: Uuid,
    user: Uuid,
) -> Vec<Value> {
    let (conn_id, mut rx) = fake_conn(cm, user);
    let msg = json!({ "type": "huddle.join", "huddle_id": huddle }).to_string();
    crate::ws_handler::handle_client_message(&msg, &conn_id, user, cm, &mut inbound()).await;
    drain_json(&mut rx)
}

async fn channel_member(pool: &PgPool, ws: Uuid, ch: Uuid) -> Uuid {
    let user = seed_user(pool).await;
    add_ws_member(pool, ws, user).await;
    add_ch_member(pool, ch, user).await;
    user
}

async fn empty(cm: &crate::connection_manager::ConnectionManager, huddle: Uuid) {
    let mut conn = cm.redis();
    let _: redis::RedisResult<()> = redis::cmd("DEL")
        .arg(format!("huddle:{huddle}:members"))
        .arg(format!("huddle:{huddle}:sockets"))
        .arg(format!("huddle:{huddle}:leaving"))
        .arg(format!("huddle:{huddle}:screens"))
        .arg(format!("huddle:{huddle}:replaced"))
        .query_async(&mut conn)
        .await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn the_huddle_snapshot_carries_no_transport(pool: PgPool) {
    let cm = manager(pool).await;
    let (first, ws, ch) = seed_member_in_channel(cm.db()).await;
    let huddle = seed_huddle(cm.db(), ws, Some(ch), first, None).await;

    let frames = join_frames(&cm, huddle, first).await;
    let snapshot = frames
        .iter()
        .find(|f| f["type"] == "huddle.members")
        .unwrap_or_else(|| panic!("a member is sent the snapshot, got: {frames:?}"));
    assert!(snapshot.get("transport").is_none(), "got: {snapshot:?}");

    empty(&cm, huddle).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn an_offer_from_an_old_client_reaches_nobody(pool: PgPool) {
    let cm = manager(pool).await;
    let a = seed_user(cm.db()).await;
    let b = seed_user(cm.db()).await;
    let huddle = Uuid::new_v4();
    cm.huddle_redis_join(huddle, a).await;
    cm.huddle_redis_join(huddle, b).await;
    let (conn_a, _rx_a) = fake_conn(&cm, a);
    let (conn_b, mut rx_b) = fake_conn(&cm, b);
    cm.join_huddle(&conn_b, huddle);

    let signal = tokio::spawn(collect_on(
        "events:huddle-signal",
        huddle,
        Duration::from_millis(300),
    ));
    let lifecycle = tokio::spawn(collect_on(
        "events:huddle",
        huddle,
        Duration::from_millis(300),
    ));
    settle().await;

    let offer = json!({
        "type": "huddle.offer",
        "huddle_id": huddle,
        "to_user_id": b,
        "sdp": { "type": "offer", "sdp": "v=0" },
    });
    send(&cm, &conn_a, a, offer.clone()).await;
    send(
        &cm,
        &conn_a,
        a,
        json!({ "type": "huddle.mute", "huddle_id": huddle, "audio_muted": true }),
    )
    .await;

    let on_signal = signal.await.expect("signal task");
    let on_lifecycle = lifecycle.await.expect("lifecycle task");
    assert!(
        has_event(&on_signal, "huddle.mute"),
        "the same sender is still heard, got: {on_signal:?}"
    );
    assert!(!has_event(&on_signal, "huddle.offer"), "got: {on_signal:?}");
    assert!(
        !has_event(&on_lifecycle, "huddle.offer"),
        "got: {on_lifecycle:?}"
    );

    crate::event_consumer::handle_event("huddle.offer", &offer, &cm).await;
    assert!(drain_json(&mut rx_b).is_empty());

    empty(&cm, huddle).await;
}

fn frame_types(rx: &mut tokio::sync::mpsc::Receiver<axum::extract::ws::Message>) -> Vec<String> {
    drain_json(rx)
        .iter()
        .filter_map(|v| v.get("type").and_then(|t| t.as_str()).map(String::from))
        .collect()
}

#[test_macros::db_test(migrations = "../migrations")]
async fn someone_in_the_huddle_from_outside_hears_its_thread_and_nothing_else(pool: PgPool) {
    let cm = manager(pool).await;
    let huddle = Uuid::new_v4();
    let channel = Uuid::new_v4();
    let root = Uuid::new_v4();
    let thread = crate::connection_manager::HuddleThread {
        channel_id: channel,
        root_id: root,
    };
    let (outsider, mut outsider_rx) = fake_conn(&cm, Uuid::new_v4());
    let (member, mut member_rx) = fake_conn(&cm, Uuid::new_v4());
    cm.join_channel(&member, channel);
    for conn in [outsider, member] {
        cm.join_huddle(&conn, huddle);
        cm.hear_huddle_thread(&conn, huddle, thread);
    }

    let reply = Uuid::new_v4();
    let elsewhere = Uuid::new_v4();
    let events = [
        (
            "message.created",
            json!({ "id": reply, "channel_id": channel, "thread_parent_id": root }),
        ),
        (
            "message.created",
            json!({ "id": elsewhere, "channel_id": channel, "thread_parent_id": null }),
        ),
        (
            "message.updated",
            json!({ "id": root, "channel_id": channel, "thread_parent_id": null }),
        ),
        (
            "reaction.added",
            json!({ "id": Uuid::new_v4(), "message_id": reply, "channel_id": channel,
                    "thread_parent_id": root, "user_id": Uuid::new_v4(), "emoji": "👍" }),
        ),
        (
            "reaction.added",
            json!({ "id": Uuid::new_v4(), "message_id": elsewhere, "channel_id": channel,
                    "thread_parent_id": null, "user_id": Uuid::new_v4(), "emoji": "👍" }),
        ),
        (
            "message.deleted",
            json!({ "message_id": reply, "channel_id": channel, "thread_parent_id": root }),
        ),
        (
            "message.created",
            json!({ "id": Uuid::new_v4(), "channel_id": Uuid::new_v4(), "thread_parent_id": root }),
        ),
    ];
    for (event_type, payload) in &events {
        crate::event_consumer::handle_event(event_type, payload, &cm).await;
    }

    assert_eq!(
        frame_types(&mut outsider_rx),
        [
            "message.new",
            "message.updated",
            "reaction.added",
            "message.deleted"
        ]
    );
    assert_eq!(
        frame_types(&mut member_rx),
        [
            "message.new",
            "message.new",
            "message.updated",
            "reaction.added",
            "reaction.added",
            "message.deleted"
        ],
        "a member hears the channel once, thread or not"
    );

    cm.leave_huddle(&outsider, huddle);
    crate::event_consumer::handle_event("message.created", &events[0].1, &cm).await;
    assert!(frame_types(&mut outsider_rx).is_empty());
}

async fn send(
    cm: &std::sync::Arc<crate::connection_manager::ConnectionManager>,
    conn_id: &Uuid,
    user: Uuid,
    msg: Value,
) {
    crate::ws_handler::handle_client_message(&msg.to_string(), conn_id, user, cm, &mut inbound())
        .await;
}

fn stroke(huddle: Uuid, sharer: Uuid, stroke: u32) -> Value {
    json!({
        "type": "huddle.draw",
        "huddle_id": huddle,
        "sharer_id": sharer,
        "stroke": stroke,
        "points": [[0.25, 0.5], [0.3, 0.55]],
        "done": false,
    })
}

fn drawn_strokes(events: &[Value]) -> Vec<u64> {
    events
        .iter()
        .filter(|e| e["event_type"] == "huddle.draw")
        .filter_map(|e| e["payload"]["stroke"].as_u64())
        .collect()
}

#[test_macros::db_test(migrations = "../migrations")]
async fn only_a_member_draws_and_only_on_a_screen_being_shared(pool: PgPool) {
    let cm = manager(pool).await;
    let sharer = seed_user(cm.db()).await;
    let viewer = seed_user(cm.db()).await;
    let outsider = seed_user(cm.db()).await;
    let huddle = Uuid::new_v4();
    cm.huddle_redis_join(huddle, sharer).await;
    cm.huddle_redis_join(huddle, viewer).await;
    let (sharer_conn, _sharer_rx) = fake_conn(&cm, sharer);
    let (viewer_conn, _viewer_rx) = fake_conn(&cm, viewer);
    let (outsider_conn, _outsider_rx) = fake_conn(&cm, outsider);

    let signal = tokio::spawn(collect_on(
        "events:huddle-signal",
        huddle,
        Duration::from_millis(400),
    ));
    settle().await;

    send(&cm, &viewer_conn, viewer, stroke(huddle, sharer, 1)).await;
    send(
        &cm,
        &sharer_conn,
        sharer,
        json!({ "type": "huddle.screenshare", "huddle_id": huddle, "sharing": true }),
    )
    .await;
    send(&cm, &viewer_conn, viewer, stroke(huddle, sharer, 2)).await;
    send(&cm, &outsider_conn, outsider, stroke(huddle, sharer, 3)).await;
    send(&cm, &viewer_conn, viewer, stroke(huddle, viewer, 4)).await;
    let mut too_long = stroke(huddle, sharer, 5);
    too_long["points"] = json!(vec![[0.5, 0.5]; 65]);
    send(&cm, &viewer_conn, viewer, too_long).await;
    let mut off_screen = stroke(huddle, sharer, 6);
    off_screen["points"] = json!([[1.5, 0.5]]);
    send(&cm, &viewer_conn, viewer, off_screen).await;
    let mut lifted = stroke(huddle, sharer, 7);
    lifted["points"] = json!([]);
    lifted["done"] = json!(true);
    send(&cm, &viewer_conn, viewer, lifted).await;

    let events = signal.await.expect("signal task");
    assert_eq!(drawn_strokes(&events), [2, 7]);
    let relayed = events
        .iter()
        .find(|e| e["event_type"] == "huddle.draw")
        .expect("a relayed stroke");
    assert_eq!(relayed["payload"]["user_id"], json!(viewer));
    assert_eq!(
        relayed["payload"]["points"],
        json!([[0.25, 0.5], [0.3, 0.55]])
    );

    empty(&cm, huddle).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn the_sharer_turning_drawing_off_drops_strokes_until_it_is_back_on(pool: PgPool) {
    let cm = manager(pool).await;
    let sharer = seed_user(cm.db()).await;
    let viewer = seed_user(cm.db()).await;
    let huddle = Uuid::new_v4();
    cm.huddle_redis_join(huddle, sharer).await;
    cm.huddle_redis_join(huddle, viewer).await;
    let (sharer_conn, _sharer_rx) = fake_conn(&cm, sharer);
    let (viewer_conn, _viewer_rx) = fake_conn(&cm, viewer);
    let share = |sharing: bool| json!({ "type": "huddle.screenshare", "huddle_id": huddle, "sharing": sharing });
    let drawing = |enabled: bool| json!({ "type": "huddle.drawing", "huddle_id": huddle, "enabled": enabled });

    let signal = tokio::spawn(collect_on(
        "events:huddle-signal",
        huddle,
        Duration::from_millis(500),
    ));
    settle().await;

    send(&cm, &viewer_conn, viewer, drawing(false)).await;
    send(&cm, &sharer_conn, sharer, share(true)).await;
    send(&cm, &sharer_conn, sharer, drawing(false)).await;
    send(&cm, &viewer_conn, viewer, stroke(huddle, sharer, 1)).await;
    send(&cm, &sharer_conn, sharer, share(true)).await;
    send(&cm, &viewer_conn, viewer, stroke(huddle, sharer, 2)).await;
    send(&cm, &sharer_conn, sharer, drawing(true)).await;
    send(&cm, &viewer_conn, viewer, stroke(huddle, sharer, 3)).await;
    send(&cm, &sharer_conn, sharer, drawing(false)).await;
    send(&cm, &sharer_conn, sharer, share(false)).await;
    send(&cm, &sharer_conn, sharer, share(true)).await;
    send(&cm, &viewer_conn, viewer, stroke(huddle, sharer, 4)).await;
    cm.huddle_redis_leave(huddle, sharer, sharer_conn, None, &[])
        .await;
    cm.huddle_redis_join(huddle, sharer).await;
    send(&cm, &viewer_conn, viewer, stroke(huddle, sharer, 5)).await;

    let events = signal.await.expect("signal task");
    assert_eq!(
        drawn_strokes(&events),
        [3, 4],
        "a re-announced share keeps drawing off; a new share starts with it on"
    );
    let switches: Vec<(Value, Value)> = events
        .iter()
        .filter(|e| e["event_type"] == "huddle.drawing")
        .map(|e| {
            (
                e["payload"]["user_id"].clone(),
                e["payload"]["enabled"].clone(),
            )
        })
        .collect();
    assert_eq!(
        switches,
        [
            (json!(sharer), json!(false)),
            (json!(sharer), json!(true)),
            (json!(sharer), json!(false)),
        ],
        "only someone sharing a screen switches its drawing"
    );

    empty(&cm, huddle).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_flood_of_strokes_is_cut_to_the_per_person_rate_without_closing_the_socket(pool: PgPool) {
    use crate::connection_manager::{DRAW_BURST, DRAW_PER_SEC};
    let cm = manager(pool).await;
    let sharer = seed_user(cm.db()).await;
    let viewer = seed_user(cm.db()).await;
    let huddle = Uuid::new_v4();
    cm.huddle_redis_join(huddle, sharer).await;
    cm.huddle_redis_join(huddle, viewer).await;
    let (sharer_conn, _sharer_rx) = fake_conn(&cm, sharer);
    let (viewer_conn, _viewer_rx) = fake_conn(&cm, viewer);
    let (second_conn, _second_rx) = fake_conn(&cm, viewer);
    send(
        &cm,
        &sharer_conn,
        sharer,
        json!({ "type": "huddle.screenshare", "huddle_id": huddle, "sharing": true }),
    )
    .await;

    let signal = tokio::spawn(collect_on(
        "events:huddle-signal",
        huddle,
        Duration::from_millis(1_500),
    ));
    settle().await;

    let sent = 200u32;
    let mut inbound = inbound();
    let started = std::time::Instant::now();
    for n in 0..sent {
        let conn = if n % 2 == 0 {
            &viewer_conn
        } else {
            &second_conn
        };
        let handled = crate::ws_handler::handle_client_message(
            &stroke(huddle, sharer, n).to_string(),
            conn,
            viewer,
            &cm,
            &mut inbound,
        )
        .await;
        assert_eq!(handled, crate::ws_handler::Inbound::Handled);
    }
    let elapsed = started.elapsed().as_secs_f32();

    let relayed = drawn_strokes(&signal.await.expect("signal task")).len() as f32;
    assert!(relayed >= DRAW_BURST, "the burst passes, got {relayed}");
    assert!(
        relayed <= DRAW_BURST + elapsed * DRAW_PER_SEC + 1.0,
        "{relayed} strokes in {elapsed}s is past the per-person rate"
    );

    empty(&cm, huddle).await;
}

#[derive(sqlx::FromRow)]
struct Staged {
    event_id: Uuid,
    event_type: String,
    workspace_id: Uuid,
    payload: Value,
    created_at: chrono::DateTime<chrono::Utc>,
    published: bool,
}

async fn staged(pool: &PgPool, huddle: Uuid) -> Vec<Staged> {
    sqlx::query_as(
        "SELECT event_id, event_type, workspace_id, payload, created_at, \
                published_at IS NOT NULL AS published \
           FROM event_outbox WHERE payload->>'huddle_id' = $1 ORDER BY id",
    )
    .bind(huddle.to_string())
    .fetch_all(pool)
    .await
    .expect("read the outbox")
}

fn staged_types(rows: &[Staged]) -> Vec<&str> {
    rows.iter().map(|row| row.event_type.as_str()).collect()
}

async fn logged(
    cm: &std::sync::Arc<crate::connection_manager::ConnectionManager>,
    workspace: Uuid,
) -> Vec<Value> {
    let mut conn = cm.redis();
    let entries: redis::streams::StreamRangeReply = redis::cmd("XRANGE")
        .arg(crate::replay::workspace_stream(workspace))
        .arg("-")
        .arg("+")
        .query_async(&mut conn)
        .await
        .expect("read the workspace log");
    entries
        .ids
        .iter()
        .filter_map(|entry| entry.get::<String>("event"))
        .filter_map(|event| serde_json::from_str(&event).ok())
        .collect()
}

async fn forget_log(
    cm: &std::sync::Arc<crate::connection_manager::ConnectionManager>,
    workspace: Uuid,
) {
    let mut conn = cm.redis();
    let _: redis::RedisResult<()> = redis::cmd("DEL")
        .arg(crate::replay::workspace_stream(workspace))
        .query_async(&mut conn)
        .await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_join_and_a_leave_redis_refused_wait_in_the_outbox(pool: PgPool) {
    let cm = std::sync::Arc::new(crate::connection_manager::ConnectionManager::new(
        pool,
        refusing_redis().await,
    ));
    let (user, ws, ch) = seed_member_in_channel(cm.db()).await;
    let huddle = seed_huddle(cm.db(), ws, Some(ch), user, None).await;
    let (conn, mut rx) = fake_conn(&cm, user);

    send(
        &cm,
        &conn,
        user,
        json!({ "type": "huddle.join", "huddle_id": huddle }),
    )
    .await;
    assert!(
        frame_types(&mut rx).contains(&"huddle.members".to_string()),
        "the person is let in while redis refuses the write"
    );
    send(
        &cm,
        &conn,
        user,
        json!({ "type": "huddle.leave", "huddle_id": huddle }),
    )
    .await;

    let rows = staged(cm.db(), huddle).await;
    assert_eq!(
        staged_types(&rows),
        ["huddle.member_joined", "huddle.member_left"]
    );
    for row in &rows {
        assert_eq!(row.workspace_id, ws);
        assert_eq!(row.payload["user_id"], json!(user));
        assert!(
            !row.published,
            "{} never reached the stream, so the relay still owes it",
            row.event_type
        );
    }
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_disconnect_redis_refused_leaves_the_leave_in_the_outbox(pool: PgPool) {
    let cm = std::sync::Arc::new(crate::connection_manager::ConnectionManager::new(
        pool,
        refusing_redis().await,
    ));
    let (user, ws, ch) = seed_member_in_channel(cm.db()).await;
    let huddle = seed_huddle(cm.db(), ws, Some(ch), user, None).await;
    let (conn, _rx) = fake_conn(&cm, user);

    send(
        &cm,
        &conn,
        user,
        json!({ "type": "huddle.join", "huddle_id": huddle }),
    )
    .await;
    crate::ws_handler::cleanup(&cm, &conn, user, &[]).await;

    let rows = staged(cm.db(), huddle).await;
    assert_eq!(
        staged_types(&rows),
        ["huddle.member_joined", "huddle.member_left"]
    );
    assert!(rows.iter().all(|row| !row.published));
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_join_the_stream_took_is_marked_and_logged_as_the_outbox_row(pool: PgPool) {
    let cm = manager(pool).await;
    let (user, ws, ch) = seed_member_in_channel(cm.db()).await;
    let huddle = seed_huddle(cm.db(), ws, Some(ch), user, None).await;
    let (conn, _rx) = fake_conn(&cm, user);
    forget_log(&cm, ws).await;

    send(
        &cm,
        &conn,
        user,
        json!({ "type": "huddle.join", "huddle_id": huddle }),
    )
    .await;
    send(
        &cm,
        &conn,
        user,
        json!({ "type": "huddle.leave", "huddle_id": huddle }),
    )
    .await;

    let rows = staged(cm.db(), huddle).await;
    assert_eq!(
        staged_types(&rows),
        ["huddle.member_joined", "huddle.member_left"]
    );
    assert!(
        rows.iter().all(|row| row.published),
        "the relay has nothing left to deliver"
    );

    let events = logged(&cm, ws).await;
    assert_eq!(events.len(), rows.len(), "got: {events:?}");
    for (event, row) in events.iter().zip(&rows) {
        assert_eq!(event["id"], json!(row.event_id));
        assert_eq!(event["event_type"], json!(row.event_type));
        assert_eq!(event["payload"], row.payload);
        let at: chrono::DateTime<chrono::Utc> =
            serde_json::from_value(event["timestamp"].clone()).expect("an event time");
        assert_eq!(at, row.created_at);
    }

    forget_log(&cm, ws).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_leave_is_logged_for_a_join_the_room_never_held(pool: PgPool) {
    let cm = manager(pool).await;
    let (user, ws, ch) = seed_member_in_channel(cm.db()).await;
    let huddle = seed_huddle(cm.db(), ws, Some(ch), user, None).await;
    let (conn, _rx) = fake_conn(&cm, user);

    send(
        &cm,
        &conn,
        user,
        json!({ "type": "huddle.join", "huddle_id": huddle }),
    )
    .await;
    empty(&cm, huddle).await;

    let lifecycle = tokio::spawn(collect_on(
        "events:huddle",
        huddle,
        Duration::from_millis(300),
    ));
    settle().await;
    send(
        &cm,
        &conn,
        user,
        json!({ "type": "huddle.leave", "huddle_id": huddle }),
    )
    .await;

    assert_eq!(
        staged_types(&staged(cm.db(), huddle).await),
        ["huddle.member_joined", "huddle.member_left"]
    );
    let events = lifecycle.await.expect("lifecycle task");
    assert!(
        has_event(&events, "huddle.member_left"),
        "the people still in the call are told, got: {events:?}"
    );

    forget_log(&cm, ws).await;
}

const GRACE: Duration = Duration::from_secs(1);

fn held_leaves_key() -> String {
    format!("huddles:leaving:test:{}", Uuid::new_v4())
}

async fn node(
    pool: PgPool,
    grace: Duration,
    held_leaves_key: &str,
) -> std::sync::Arc<crate::connection_manager::ConnectionManager> {
    let cm = manager_holding_leaves(pool, grace, held_leaves_key).await;
    let sweeping = cm.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(25)).await;
            crate::ws_handler::finish_held_leaves(&sweeping).await;
        }
    });
    cm
}

async fn close_socket(
    cm: &std::sync::Arc<crate::connection_manager::ConnectionManager>,
    conn: &Uuid,
    user: Uuid,
) {
    crate::ws_handler::cleanup(cm, conn, user, &[]).await;
}

async fn join_on_a_new_socket(
    cm: &std::sync::Arc<crate::connection_manager::ConnectionManager>,
    huddle: Uuid,
    user: Uuid,
) -> (Uuid, Vec<String>) {
    let (conn, mut rx) = fake_conn(cm, user);
    send(
        cm,
        &conn,
        user,
        json!({ "type": "huddle.join", "huddle_id": huddle }),
    )
    .await;
    (conn, frame_types(&mut rx))
}

fn events_of<'a>(events: &'a [Value], event_type: &str, user: Uuid) -> Vec<&'a Value> {
    events
        .iter()
        .filter(|e| e["event_type"] == json!(event_type) && e["payload"]["user_id"] == json!(user))
        .collect()
}

async fn database_time(pool: &PgPool) -> chrono::DateTime<chrono::Utc> {
    sqlx::query_scalar("SELECT NOW()")
        .fetch_one(pool)
        .await
        .expect("read the database clock")
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_socket_that_closes_and_is_back_within_the_grace_never_left(pool: PgPool) {
    let cm = node(pool, GRACE, &held_leaves_key()).await;
    let (user, ws, ch) = seed_member_in_channel(cm.db()).await;
    let other = channel_member(cm.db(), ws, ch).await;
    let huddle = seed_huddle(cm.db(), ws, Some(ch), user, None).await;
    forget_log(&cm, ws).await;
    let (first, _) = join_on_a_new_socket(&cm, huddle, user).await;
    let (_other_conn, _) = join_on_a_new_socket(&cm, huddle, other).await;

    let lifecycle = tokio::spawn(collect_on("events:huddle", huddle, GRACE * 3));
    settle().await;
    close_socket(&cm, &first, user).await;
    let (_second, frames) = join_on_a_new_socket(&cm, huddle, user).await;
    assert!(
        frames.contains(&"huddle.members".to_string()),
        "the person is let back in, got: {frames:?}"
    );

    let events = lifecycle.await.expect("lifecycle task");
    assert!(
        events_of(&events, "huddle.member_left", user).is_empty(),
        "nobody is told the person left, got: {events:?}"
    );
    assert_eq!(
        events_of(&events, "huddle.member_joined", user).len(),
        1,
        "the others are asked for their state again, got: {events:?}"
    );
    assert_eq!(
        staged_types(&staged(cm.db(), huddle).await),
        ["huddle.member_joined", "huddle.member_joined"],
        "the call record holds the two first joins and nothing since"
    );
    assert_eq!(logged(&cm, ws).await.len(), 2);
    assert!(cm.huddle_redis_members(huddle).await.contains(&user));

    empty(&cm, huddle).await;
    forget_log(&cm, ws).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_socket_that_comes_back_on_another_node_never_left(pool: PgPool) {
    let held = held_leaves_key();
    let closing = node(pool.clone(), GRACE, &held).await;
    let taking = node(pool, GRACE, &held).await;
    let (user, ws, ch) = seed_member_in_channel(closing.db()).await;
    let huddle = seed_huddle(closing.db(), ws, Some(ch), user, None).await;
    forget_log(&closing, ws).await;
    let (first, _) = join_on_a_new_socket(&closing, huddle, user).await;

    let lifecycle = tokio::spawn(collect_on("events:huddle", huddle, GRACE * 3));
    settle().await;
    close_socket(&closing, &first, user).await;
    let (_second, frames) = join_on_a_new_socket(&taking, huddle, user).await;
    assert!(frames.contains(&"huddle.members".to_string()));

    let events = lifecycle.await.expect("lifecycle task");
    assert!(
        events_of(&events, "huddle.member_left", user).is_empty(),
        "the node that lost the socket drops its leave, got: {events:?}"
    );
    assert_eq!(
        staged_types(&staged(closing.db(), huddle).await),
        ["huddle.member_joined"]
    );
    assert!(closing.huddle_redis_members(huddle).await.contains(&user));

    empty(&closing, huddle).await;
    forget_log(&closing, ws).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_socket_that_never_comes_back_leaves_after_the_grace_dated_by_the_close(pool: PgPool) {
    let grace = Duration::from_millis(1500);
    let cm = node(pool, grace, &held_leaves_key()).await;
    let (user, ws, ch) = seed_member_in_channel(cm.db()).await;
    let huddle = seed_huddle(cm.db(), ws, Some(ch), user, None).await;
    forget_log(&cm, ws).await;
    let (conn, _) = join_on_a_new_socket(&cm, huddle, user).await;

    let during = tokio::spawn(collect_on("events:huddle", huddle, grace / 2));
    let whole = tokio::spawn(collect_on("events:huddle", huddle, grace * 2));
    settle().await;
    let before = database_time(cm.db()).await;
    close_socket(&cm, &conn, user).await;
    let after = database_time(cm.db()).await;

    let during = during.await.expect("lifecycle task");
    assert!(
        events_of(&during, "huddle.member_left", user).is_empty(),
        "the leave waits for the grace, got: {during:?}"
    );
    assert!(cm.huddle_redis_members(huddle).await.contains(&user));

    let whole = whole.await.expect("lifecycle task");
    assert_eq!(
        events_of(&whole, "huddle.member_left", user).len(),
        1,
        "the leave goes out once the grace is over, got: {whole:?}"
    );
    let rows = staged(cm.db(), huddle).await;
    assert_eq!(
        staged_types(&rows),
        ["huddle.member_joined", "huddle.member_left"]
    );
    let left = &rows[1];
    assert!(left.published, "the stream took the leave");
    let claimed: bool =
        sqlx::query_scalar("SELECT claimed_at IS NOT NULL FROM event_outbox WHERE event_id = $1")
            .bind(left.event_id)
            .fetch_one(cm.db())
            .await
            .expect("read the claim");
    assert!(
        claimed,
        "a row this old is the gateway's for the relay's lease, or the relay would publish it too"
    );
    assert!(
        left.created_at > before - chrono::Duration::milliseconds(100)
            && left.created_at < after + chrono::Duration::milliseconds(750),
        "the leave is dated by the close ({before} to {after}), not by the end of the grace: {}",
        left.created_at
    );
    assert!(!cm.huddle_redis_members(huddle).await.contains(&user));

    forget_log(&cm, ws).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_leave_held_by_a_node_that_is_gone_is_finished_by_another(pool: PgPool) {
    let held = held_leaves_key();
    let gone = manager_holding_leaves(pool.clone(), GRACE, &held).await;
    let (user, ws, ch) = seed_member_in_channel(gone.db()).await;
    let huddle = seed_huddle(gone.db(), ws, Some(ch), user, None).await;
    forget_log(&gone, ws).await;
    let (conn, _) = join_on_a_new_socket(&gone, huddle, user).await;
    close_socket(&gone, &conn, user).await;
    tokio::time::sleep(GRACE * 2).await;
    assert_eq!(
        staged_types(&staged(gone.db(), huddle).await),
        ["huddle.member_joined"],
        "nothing finishes a held leave on a node that stopped"
    );

    let lifecycle = tokio::spawn(collect_on("events:huddle", huddle, GRACE));
    settle().await;
    let other = node(pool, GRACE, &held).await;

    let events = lifecycle.await.expect("lifecycle task");
    assert_eq!(
        events_of(&events, "huddle.member_left", user).len(),
        1,
        "got: {events:?}"
    );
    assert_eq!(
        staged_types(&staged(other.db(), huddle).await),
        ["huddle.member_joined", "huddle.member_left"]
    );
    assert!(!other.huddle_redis_members(huddle).await.contains(&user));

    forget_log(&other, ws).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn leaving_while_a_closed_socket_is_held_is_told_at_once_and_only_once(pool: PgPool) {
    let cm = node(pool, GRACE, &held_leaves_key()).await;
    let (user, ws, ch) = seed_member_in_channel(cm.db()).await;
    let huddle = seed_huddle(cm.db(), ws, Some(ch), user, None).await;
    forget_log(&cm, ws).await;
    let (first, _) = join_on_a_new_socket(&cm, huddle, user).await;
    close_socket(&cm, &first, user).await;

    let at_once = tokio::spawn(collect_on("events:huddle", huddle, GRACE / 2));
    let whole = tokio::spawn(collect_on("events:huddle", huddle, GRACE * 3));
    settle().await;
    let (second, _rx) = fake_conn(&cm, user);
    send(
        &cm,
        &second,
        user,
        json!({ "type": "huddle.leave", "huddle_id": huddle }),
    )
    .await;

    let at_once = at_once.await.expect("lifecycle task");
    assert_eq!(
        events_of(&at_once, "huddle.member_left", user).len(),
        1,
        "a leave the person asked for does not wait, got: {at_once:?}"
    );
    let whole = whole.await.expect("lifecycle task");
    assert_eq!(
        events_of(&whole, "huddle.member_left", user).len(),
        1,
        "the held leave is dropped, got: {whole:?}"
    );
    assert_eq!(
        staged_types(&staged(cm.db(), huddle).await),
        ["huddle.member_joined", "huddle.member_left"]
    );

    forget_log(&cm, ws).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn the_only_person_in_a_huddle_keeps_it_when_their_socket_closes_and_comes_back(
    pool: PgPool,
) {
    let cm = node(pool, GRACE, &held_leaves_key()).await;
    let (user, ws, ch) = seed_member_in_channel(cm.db()).await;
    let huddle = seed_huddle(cm.db(), ws, Some(ch), user, None).await;
    forget_log(&cm, ws).await;
    let (first, _) = join_on_a_new_socket(&cm, huddle, user).await;

    close_socket(&cm, &first, user).await;
    let (_second, frames) = join_on_a_new_socket(&cm, huddle, user).await;
    assert!(frames.contains(&"huddle.members".to_string()));
    tokio::time::sleep(GRACE * 2).await;

    let rows = staged(cm.db(), huddle).await;
    assert_eq!(
        staged_types(&rows),
        ["huddle.member_joined"],
        "the worker is never told the huddle emptied, so it does not end it"
    );
    let events = logged(&cm, ws).await;
    assert_eq!(events.len(), 1, "got: {events:?}");
    assert_eq!(events[0]["event_type"], "huddle.member_joined");
    assert_eq!(cm.huddle_redis_members(huddle).await, vec![user]);

    empty(&cm, huddle).await;
    forget_log(&cm, ws).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_join_refused_because_the_huddle_ended_says_so_to_someone_it_would_have_let_in(
    pool: PgPool,
) {
    let cm = manager(pool).await;
    let (owner, ws, ch) = seed_member_in_channel(cm.db()).await;
    let stranger = seed_user(cm.db()).await;
    add_ws_member(cm.db(), ws, stranger).await;
    let huddle = seed_huddle(cm.db(), ws, Some(ch), owner, None).await;
    sqlx::query("UPDATE huddle_sessions SET ended_at = NOW() WHERE id = $1")
        .bind(huddle)
        .execute(cm.db())
        .await
        .expect("end huddle");

    let frames = join_frames(&cm, huddle, owner).await;
    assert_eq!(frames.len(), 1, "got: {frames:?}");
    assert_eq!(frames[0]["type"], "huddle.ended");
    assert_eq!(frames[0]["huddle_id"], json!(huddle));
    assert_eq!(frames[0]["workspace_id"], json!(ws));
    assert!(
        frames[0]["channel_id"].is_null(),
        "it names no channel, so it takes down no banner of a newer huddle there"
    );

    assert!(
        join_frames(&cm, huddle, stranger).await.is_empty(),
        "someone the huddle would never have let in is told nothing"
    );
    assert!(staged(cm.db(), huddle).await.is_empty());
    assert!(cm.huddle_redis_members(huddle).await.is_empty());
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_huddle_ending_reaches_whoever_was_invited_to_it(pool: PgPool) {
    let cm = manager(pool).await;
    let (owner, ws, ch) = seed_member_in_channel(cm.db()).await;
    let invited = seed_user(cm.db()).await;
    add_ws_member(cm.db(), ws, invited).await;
    let bystander = seed_user(cm.db()).await;
    add_ws_member(cm.db(), ws, bystander).await;
    let huddle = seed_huddle(cm.db(), ws, Some(ch), owner, None).await;
    invite_to_huddle(cm.db(), huddle, invited, owner).await;
    let (_invited_conn, mut invited_rx) = fake_conn(&cm, invited);
    let (_bystander_conn, mut bystander_rx) = fake_conn(&cm, bystander);

    let ended = json!({
        "huddle_id": huddle,
        "workspace_id": ws,
        "channel_id": ch,
        "dm_partner_id": null,
        "initiator_id": owner,
    });
    crate::event_consumer::handle_event("huddle.ended", &ended, &cm).await;

    assert_eq!(
        frame_types(&mut invited_rx),
        ["huddle.ended"],
        "their ring has a call to stop for"
    );
    assert!(frame_types(&mut bystander_rx).is_empty());
}

fn leave(huddle: Uuid) -> Value {
    json!({ "type": "huddle.leave", "huddle_id": huddle })
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_socket_one_node_closes_late_does_not_take_out_a_person_who_joined_again_on_another(
    pool: PgPool,
) {
    let held = held_leaves_key();
    let slow = manager_holding_leaves(pool.clone(), GRACE, &held).await;
    let taking = manager_holding_leaves(pool.clone(), GRACE, &held).await;
    let _finishing = node(pool, GRACE, &held).await;
    let (user, ws, ch) = seed_member_in_channel(slow.db()).await;
    let huddle = seed_huddle(slow.db(), ws, Some(ch), user, None).await;
    forget_log(&slow, ws).await;
    let (dead, _) = join_on_a_new_socket(&slow, huddle, user).await;
    let (_alive, frames) = join_on_a_new_socket(&taking, huddle, user).await;
    assert!(frames.contains(&"huddle.members".to_string()));

    let lifecycle = tokio::spawn(collect_on("events:huddle", huddle, GRACE * 3));
    settle().await;
    close_socket(&slow, &dead, user).await;

    let events = lifecycle.await.expect("lifecycle task");
    assert!(
        events_of(&events, "huddle.member_left", user).is_empty(),
        "the person is in the call through the other node, got: {events:?}"
    );
    assert_eq!(
        staged_types(&staged(slow.db(), huddle).await),
        ["huddle.member_joined", "huddle.member_joined"],
        "the worker is told of no leave, so it does not end the huddle"
    );
    assert_eq!(taking.huddle_redis_members(huddle).await, vec![user]);

    empty(&slow, huddle).await;
    forget_log(&slow, ws).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_person_in_a_huddle_through_two_nodes_leaves_when_their_last_socket_closes(pool: PgPool) {
    let held = held_leaves_key();
    let one = manager_holding_leaves(pool.clone(), GRACE, &held).await;
    let other = manager_holding_leaves(pool.clone(), GRACE, &held).await;
    let _finishing = node(pool, GRACE, &held).await;
    let (user, ws, ch) = seed_member_in_channel(one.db()).await;
    let huddle = seed_huddle(one.db(), ws, Some(ch), user, None).await;
    forget_log(&one, ws).await;
    let (first, _) = join_on_a_new_socket(&one, huddle, user).await;
    let (second, _) = join_on_a_new_socket(&other, huddle, user).await;

    let after_the_first = tokio::spawn(collect_on("events:huddle", huddle, GRACE * 2));
    settle().await;
    close_socket(&one, &first, user).await;
    let events = after_the_first.await.expect("lifecycle task");
    assert!(
        events_of(&events, "huddle.member_left", user).is_empty(),
        "one tab of two closing is not a leave, got: {events:?}"
    );
    assert!(one.huddle_redis_members(huddle).await.contains(&user));

    let after_the_second = tokio::spawn(collect_on("events:huddle", huddle, GRACE * 3));
    settle().await;
    close_socket(&other, &second, user).await;
    let events = after_the_second.await.expect("lifecycle task");
    assert_eq!(
        events_of(&events, "huddle.member_left", user).len(),
        1,
        "the last socket closing is, got: {events:?}"
    );
    assert_eq!(
        staged_types(&staged(one.db(), huddle).await),
        [
            "huddle.member_joined",
            "huddle.member_joined",
            "huddle.member_left"
        ]
    );
    assert!(one.huddle_redis_members(huddle).await.is_empty());

    forget_log(&one, ws).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn leaving_on_one_socket_keeps_a_person_who_is_in_the_huddle_through_another_node(
    pool: PgPool,
) {
    let one = manager(pool.clone()).await;
    let other = manager(pool).await;
    let (user, ws, ch) = seed_member_in_channel(one.db()).await;
    let huddle = seed_huddle(one.db(), ws, Some(ch), user, None).await;
    forget_log(&one, ws).await;
    let (first, _) = join_on_a_new_socket(&one, huddle, user).await;
    let (second, _) = join_on_a_new_socket(&other, huddle, user).await;

    let after_the_first = tokio::spawn(collect_on(
        "events:huddle",
        huddle,
        Duration::from_millis(400),
    ));
    settle().await;
    send(&one, &first, user, leave(huddle)).await;
    let events = after_the_first.await.expect("lifecycle task");
    assert!(
        events_of(&events, "huddle.member_left", user).is_empty(),
        "the window that was replaced leaving is not the person leaving, got: {events:?}"
    );
    assert_eq!(other.huddle_redis_members(huddle).await, vec![user]);

    let after_the_second = tokio::spawn(collect_on(
        "events:huddle",
        huddle,
        Duration::from_millis(400),
    ));
    settle().await;
    send(&other, &second, user, leave(huddle)).await;
    let events = after_the_second.await.expect("lifecycle task");
    assert_eq!(
        events_of(&events, "huddle.member_left", user).len(),
        1,
        "leaving on the last socket is told at once, got: {events:?}"
    );
    assert_eq!(
        staged_types(&staged(one.db(), huddle).await),
        [
            "huddle.member_joined",
            "huddle.member_joined",
            "huddle.member_left"
        ]
    );
    assert!(one.huddle_redis_members(huddle).await.is_empty());

    forget_log(&one, ws).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_socket_whose_node_died_stops_holding_the_person_once_nothing_renews_it(pool: PgPool) {
    let held = held_leaves_key();
    let lifetime = Duration::from_millis(400);
    let died = manager_forgetting_sockets(pool.clone(), GRACE, &held, lifetime).await;
    let alive = node(pool, GRACE, &held).await;
    let (user, ws, ch) = seed_member_in_channel(alive.db()).await;
    let huddle = seed_huddle(alive.db(), ws, Some(ch), user, None).await;
    forget_log(&alive, ws).await;
    let (_lost, _) = join_on_a_new_socket(&died, huddle, user).await;
    let (conn, _) = join_on_a_new_socket(&alive, huddle, user).await;
    tokio::time::sleep(lifetime * 2).await;

    let lifecycle = tokio::spawn(collect_on("events:huddle", huddle, GRACE * 3));
    settle().await;
    close_socket(&alive, &conn, user).await;

    let events = lifecycle.await.expect("lifecycle task");
    assert_eq!(
        events_of(&events, "huddle.member_left", user).len(),
        1,
        "a socket nobody will ever close does not keep the person in, got: {events:?}"
    );
    assert!(alive.huddle_redis_members(huddle).await.is_empty());

    forget_log(&alive, ws).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_held_leave_is_dropped_when_a_heartbeat_shows_another_socket_of_the_person(pool: PgPool) {
    let held = held_leaves_key();
    let closing = manager_holding_leaves(pool.clone(), GRACE, &held).await;
    let beating = manager_holding_leaves(pool.clone(), GRACE, &held).await;
    let (user, ws, ch) = seed_member_in_channel(closing.db()).await;
    let huddle = seed_huddle(closing.db(), ws, Some(ch), user, None).await;
    forget_log(&closing, ws).await;
    let (first, _) = join_on_a_new_socket(&closing, huddle, user).await;
    close_socket(&closing, &first, user).await;
    let (unrecorded, _rx) = fake_conn(&beating, user);
    beating.join_huddle(&unrecorded, huddle);
    beating.huddle_redis_refresh_conn(&unrecorded, user).await;

    let lifecycle = tokio::spawn(collect_on("events:huddle", huddle, GRACE * 3));
    settle().await;
    let finishing = node(pool, GRACE, &held).await;

    let events = lifecycle.await.expect("lifecycle task");
    assert!(
        events_of(&events, "huddle.member_left", user).is_empty(),
        "the hold is not for the person's last socket any more, got: {events:?}"
    );
    assert_eq!(
        staged_types(&staged(finishing.db(), huddle).await),
        ["huddle.member_joined"]
    );
    assert_eq!(finishing.huddle_redis_members(huddle).await, vec![user]);

    empty(&finishing, huddle).await;
    forget_log(&finishing, ws).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_node_that_shuts_down_holds_a_leave_for_every_socket_it_had_in_a_huddle(pool: PgPool) {
    let held = held_leaves_key();
    let stopping = manager_holding_leaves(pool.clone(), GRACE, &held).await;
    let (stays_away, ws, ch) = seed_member_in_channel(stopping.db()).await;
    let comes_back = channel_member(stopping.db(), ws, ch).await;
    let huddle = seed_huddle(stopping.db(), ws, Some(ch), stays_away, None).await;
    forget_log(&stopping, ws).await;
    let (dropped, _) = join_on_a_new_socket(&stopping, huddle, stays_away).await;
    let (_also_dropped, _) = join_on_a_new_socket(&stopping, huddle, comes_back).await;

    let lifecycle = tokio::spawn(collect_on("events:huddle", huddle, GRACE * 3));
    settle().await;
    let before = database_time(stopping.db()).await;
    assert_eq!(
        crate::ws_handler::hold_huddles_for_shutdown(&stopping).await,
        2
    );
    let after = database_time(stopping.db()).await;
    stopping
        .huddle_redis_refresh_conn(&dropped, stays_away)
        .await;
    let other = manager_holding_leaves(pool.clone(), GRACE, &held).await;
    let (_again, frames) = join_on_a_new_socket(&other, huddle, comes_back).await;
    assert!(
        frames.contains(&"huddle.members".to_string()),
        "whoever reconnects to another node is let back in, got: {frames:?}"
    );
    let _finishing = node(pool, GRACE, &held).await;

    let events = lifecycle.await.expect("lifecycle task");
    assert_eq!(
        events_of(&events, "huddle.member_left", stays_away).len(),
        1,
        "whoever does not come back has left, got: {events:?}"
    );
    assert!(
        events_of(&events, "huddle.member_left", comes_back).is_empty(),
        "whoever came back never left, got: {events:?}"
    );
    let rows = staged(other.db(), huddle).await;
    assert_eq!(
        staged_types(&rows),
        [
            "huddle.member_joined",
            "huddle.member_joined",
            "huddle.member_left"
        ]
    );
    let left = &rows[2];
    assert_eq!(left.payload["user_id"], json!(stays_away));
    assert!(
        left.created_at > before - chrono::Duration::milliseconds(100)
            && left.created_at < after + chrono::Duration::milliseconds(750),
        "the leave is dated by the shutdown ({before} to {after}): {}",
        left.created_at
    );
    assert_eq!(other.huddle_redis_members(huddle).await, vec![comes_back]);

    empty(&other, huddle).await;
    forget_log(&other, ws).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_node_that_is_shutting_down_lets_nobody_into_a_huddle(pool: PgPool) {
    let stopping = manager_holding_leaves(pool, GRACE, &held_leaves_key()).await;
    let (user, ws, ch) = seed_member_in_channel(stopping.db()).await;
    let huddle = seed_huddle(stopping.db(), ws, Some(ch), user, None).await;
    assert_eq!(
        crate::ws_handler::hold_huddles_for_shutdown(&stopping).await,
        0
    );

    let (_conn, frames) = join_on_a_new_socket(&stopping, huddle, user).await;

    assert!(
        frames.is_empty(),
        "the client joins on its next socket instead, got: {frames:?}"
    );
    assert!(stopping.huddle_redis_members(huddle).await.is_empty());
    assert!(staged(stopping.db(), huddle).await.is_empty());
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_node_that_has_just_started_gives_people_time_to_come_back_before_it_finishes_a_leave(
    pool: PgPool,
) {
    let held = held_leaves_key();
    let grace = Duration::from_millis(200);
    let startup_wait = Duration::from_secs(2);
    let stopped = manager_holding_leaves(pool.clone(), grace, &held).await;
    let (gone, ws, ch) = seed_member_in_channel(stopped.db()).await;
    let returns = channel_member(stopped.db(), ws, ch).await;
    let huddle = seed_huddle(stopped.db(), ws, Some(ch), gone, None).await;
    forget_log(&stopped, ws).await;
    join_on_a_new_socket(&stopped, huddle, gone).await;
    join_on_a_new_socket(&stopped, huddle, returns).await;
    crate::ws_handler::hold_huddles_for_shutdown(&stopped).await;
    tokio::time::sleep(grace * 2).await;

    let during = tokio::spawn(collect_on("events:huddle", huddle, startup_wait / 2));
    let whole = tokio::spawn(collect_on("events:huddle", huddle, startup_wait * 2));
    settle().await;
    let started = manager_holding_leaves(pool, grace, &held).await;
    tokio::spawn(crate::ws_handler::keep_finishing_held_leaves(
        started.clone(),
        startup_wait,
        Duration::from_millis(25),
    ));
    let (_back, frames) = join_on_a_new_socket(&started, huddle, returns).await;
    assert!(frames.contains(&"huddle.members".to_string()));

    let during = during.await.expect("lifecycle task");
    assert!(
        !has_event(&during, "huddle.member_left"),
        "the restart took longer than the grace and nobody has left yet, got: {during:?}"
    );
    let whole = whole.await.expect("lifecycle task");
    assert_eq!(
        events_of(&whole, "huddle.member_left", gone).len(),
        1,
        "got: {whole:?}"
    );
    assert!(
        events_of(&whole, "huddle.member_left", returns).is_empty(),
        "got: {whole:?}"
    );
    assert_eq!(started.huddle_redis_members(huddle).await, vec![returns]);

    empty(&started, huddle).await;
    forget_log(&started, ws).await;
}

fn join(huddle: Uuid) -> Value {
    json!({ "type": "huddle.join", "huddle_id": huddle })
}

fn join_replacing(huddle: Uuid, replaced: Uuid) -> Value {
    json!({ "type": "huddle.join", "huddle_id": huddle, "replaces_connection_id": replaced })
}

#[test_macros::db_test(migrations = "../migrations")]
async fn leaving_on_the_socket_that_replaced_a_dead_one_takes_the_person_out_at_once(pool: PgPool) {
    let cm = node(pool, GRACE, &held_leaves_key()).await;
    let (user, ws, ch) = seed_member_in_channel(cm.db()).await;
    let huddle = seed_huddle(cm.db(), ws, Some(ch), user, None).await;
    forget_log(&cm, ws).await;
    let (dead, _still_open_on_the_node) = fake_conn(&cm, user);
    send(&cm, &dead, user, join(huddle)).await;
    let (alive, _alive_rx) = fake_conn(&cm, user);
    send(&cm, &alive, user, join_replacing(huddle, dead)).await;

    let at_once = tokio::spawn(collect_on("events:huddle", huddle, GRACE / 2));
    let whole = tokio::spawn(collect_on("events:huddle", huddle, GRACE * 3));
    settle().await;
    send(&cm, &alive, user, leave(huddle)).await;

    let at_once = at_once.await.expect("lifecycle task");
    assert_eq!(
        events_of(&at_once, "huddle.member_left", user).len(),
        1,
        "the socket the node has not closed yet does not keep the person in, got: {at_once:?}"
    );
    assert!(cm.huddle_redis_members(huddle).await.is_empty());

    close_socket(&cm, &dead, user).await;
    let whole = whole.await.expect("lifecycle task");
    assert_eq!(
        events_of(&whole, "huddle.member_left", user).len(),
        1,
        "the node closing the dead socket later is not a second leave, got: {whole:?}"
    );
    assert_eq!(
        staged_types(&staged(cm.db(), huddle).await),
        [
            "huddle.member_joined",
            "huddle.member_joined",
            "huddle.member_left"
        ]
    );

    empty(&cm, huddle).await;
    forget_log(&cm, ws).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_socket_that_was_replaced_is_not_renewed_by_the_node_that_still_has_it(pool: PgPool) {
    let held = held_leaves_key();
    let slow = manager_holding_leaves(pool.clone(), GRACE, &held).await;
    let taking = manager_holding_leaves(pool.clone(), GRACE, &held).await;
    let _finishing = node(pool, GRACE, &held).await;
    let (user, ws, ch) = seed_member_in_channel(slow.db()).await;
    let huddle = seed_huddle(slow.db(), ws, Some(ch), user, None).await;
    forget_log(&slow, ws).await;
    let (dead, _still_open_on_the_node) = fake_conn(&slow, user);
    send(&slow, &dead, user, join(huddle)).await;
    let (alive, _alive_rx) = fake_conn(&taking, user);
    send(&taking, &alive, user, join_replacing(huddle, dead)).await;

    slow.huddle_redis_refresh_conn(&dead, user).await;
    assert_eq!(taking.huddle_redis_members(huddle).await, vec![user]);

    let at_once = tokio::spawn(collect_on("events:huddle", huddle, GRACE / 2));
    let whole = tokio::spawn(collect_on("events:huddle", huddle, GRACE * 3));
    settle().await;
    send(&taking, &alive, user, leave(huddle)).await;

    let at_once = at_once.await.expect("lifecycle task");
    assert_eq!(
        events_of(&at_once, "huddle.member_left", user).len(),
        1,
        "leaving on the socket that replaced it is told at once, got: {at_once:?}"
    );

    slow.huddle_redis_refresh_conn(&dead, user).await;
    close_socket(&slow, &dead, user).await;
    let whole = whole.await.expect("lifecycle task");
    assert_eq!(
        events_of(&whole, "huddle.member_left", user).len(),
        1,
        "got: {whole:?}"
    );
    assert!(
        taking.huddle_redis_members(huddle).await.is_empty(),
        "no heartbeat of the dead socket puts the person back"
    );

    empty(&slow, huddle).await;
    forget_log(&slow, ws).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_person_who_goes_away_after_a_reconnect_leaves_after_the_grace_on_the_node_that_has_their_dead_socket(
    pool: PgPool,
) {
    let held = held_leaves_key();
    let slow = node(pool.clone(), GRACE, &held).await;
    let taking = manager_holding_leaves(pool, GRACE, &held).await;
    let (user, ws, ch) = seed_member_in_channel(slow.db()).await;
    let huddle = seed_huddle(slow.db(), ws, Some(ch), user, None).await;
    forget_log(&slow, ws).await;
    let (dead, _still_open_on_the_node) = fake_conn(&slow, user);
    send(&slow, &dead, user, join(huddle)).await;
    let (alive, _alive_rx) = fake_conn(&taking, user);
    send(&taking, &alive, user, join_replacing(huddle, dead)).await;

    let after_the_close = tokio::spawn(collect_on("events:huddle", huddle, GRACE * 3));
    settle().await;
    close_socket(&taking, &alive, user).await;
    let events = after_the_close.await.expect("lifecycle task");
    assert_eq!(
        events_of(&events, "huddle.member_left", user).len(),
        1,
        "the node finishing the leave does not count the socket that was replaced, got: {events:?}"
    );
    assert!(slow.huddle_redis_members(huddle).await.is_empty());

    let after_the_dead_one = tokio::spawn(collect_on("events:huddle", huddle, GRACE * 3));
    settle().await;
    close_socket(&slow, &dead, user).await;
    let events = after_the_dead_one.await.expect("lifecycle task");
    assert!(
        events_of(&events, "huddle.member_left", user).is_empty(),
        "the dead socket closing later is not a second leave, got: {events:?}"
    );
    assert_eq!(
        staged_types(&staged(slow.db(), huddle).await),
        [
            "huddle.member_joined",
            "huddle.member_joined",
            "huddle.member_left"
        ]
    );

    empty(&slow, huddle).await;
    forget_log(&slow, ws).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_join_that_names_another_persons_connection_takes_nothing_from_them(pool: PgPool) {
    let one = manager(pool.clone()).await;
    let other = manager(pool).await;
    let (person, ws, ch) = seed_member_in_channel(one.db()).await;
    let somebody_else = channel_member(one.db(), ws, ch).await;
    let huddle = seed_huddle(one.db(), ws, Some(ch), person, None).await;
    forget_log(&one, ws).await;
    let (named, _named_rx) = fake_conn(&one, person);
    send(&one, &named, person, join(huddle)).await;
    let (second, _second_rx) = fake_conn(&other, person);
    send(&other, &second, person, join(huddle)).await;

    let (theirs, _their_rx) = fake_conn(&other, somebody_else);
    send(
        &other,
        &theirs,
        somebody_else,
        join_replacing(huddle, named),
    )
    .await;
    one.huddle_redis_refresh_conn(&named, person).await;

    let lifecycle = tokio::spawn(collect_on(
        "events:huddle",
        huddle,
        Duration::from_millis(400),
    ));
    settle().await;
    send(&other, &second, person, leave(huddle)).await;
    let events = lifecycle.await.expect("lifecycle task");
    assert!(
        events_of(&events, "huddle.member_left", person).is_empty(),
        "the person is still in through the socket somebody else named, got: {events:?}"
    );
    assert!(other.huddle_redis_members(huddle).await.contains(&person));

    empty(&one, huddle).await;
    forget_log(&one, ws).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_socket_that_was_named_as_replaced_counts_again_once_it_joins_again(pool: PgPool) {
    let one = manager(pool.clone()).await;
    let other = manager(pool).await;
    let (user, ws, ch) = seed_member_in_channel(one.db()).await;
    let huddle = seed_huddle(one.db(), ws, Some(ch), user, None).await;
    forget_log(&one, ws).await;
    let (first, _first_rx) = fake_conn(&one, user);
    send(&one, &first, user, join(huddle)).await;
    let (second, _second_rx) = fake_conn(&other, user);
    send(&other, &second, user, join_replacing(huddle, first)).await;
    send(&one, &first, user, join(huddle)).await;

    let lifecycle = tokio::spawn(collect_on(
        "events:huddle",
        huddle,
        Duration::from_millis(400),
    ));
    settle().await;
    send(&other, &second, user, leave(huddle)).await;
    one.huddle_redis_refresh_conn(&first, user).await;
    let events = lifecycle.await.expect("lifecycle task");
    assert!(
        events_of(&events, "huddle.member_left", user).is_empty(),
        "the socket that joined again holds the person in, got: {events:?}"
    );
    assert_eq!(one.huddle_redis_members(huddle).await, vec![user]);

    empty(&one, huddle).await;
    forget_log(&one, ws).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_replaced_socket_closing_takes_out_a_person_nothing_else_will(pool: PgPool) {
    let held = held_leaves_key();
    let lifetime = Duration::from_millis(400);
    let died = manager_forgetting_sockets(pool.clone(), GRACE, &held, lifetime).await;
    let slow = node(pool, GRACE, &held).await;
    let (user, ws, ch) = seed_member_in_channel(slow.db()).await;
    let huddle = seed_huddle(slow.db(), ws, Some(ch), user, None).await;
    forget_log(&slow, ws).await;
    let (dead, _still_open_on_the_node) = fake_conn(&slow, user);
    send(&slow, &dead, user, join(huddle)).await;
    let (lost, _lost_rx) = fake_conn(&died, user);
    send(&died, &lost, user, join_replacing(huddle, dead)).await;
    tokio::time::sleep(lifetime * 2).await;

    let lifecycle = tokio::spawn(collect_on("events:huddle", huddle, GRACE * 3));
    settle().await;
    close_socket(&slow, &dead, user).await;

    let events = lifecycle.await.expect("lifecycle task");
    assert_eq!(
        events_of(&events, "huddle.member_left", user).len(),
        1,
        "the person is still listed and has no socket left that counts, got: {events:?}"
    );
    assert!(slow.huddle_redis_members(huddle).await.is_empty());

    empty(&slow, huddle).await;
    forget_log(&slow, ws).await;
}

fn leave_replacing(huddle: Uuid, replaced: Uuid) -> Value {
    json!({ "type": "huddle.leave", "huddle_id": huddle, "replaces_connection_id": replaced })
}

#[test_macros::db_test(migrations = "../migrations")]
async fn leaving_on_a_socket_that_never_joined_takes_out_a_person_held_by_the_dead_socket_it_names(
    pool: PgPool,
) {
    let cm = node(pool, GRACE, &held_leaves_key()).await;
    let (user, ws, ch) = seed_member_in_channel(cm.db()).await;
    let huddle = seed_huddle(cm.db(), ws, Some(ch), user, None).await;
    forget_log(&cm, ws).await;
    let (dead, _still_open_on_the_node) = fake_conn(&cm, user);
    send(&cm, &dead, user, join(huddle)).await;
    let (alive, _alive_rx) = fake_conn(&cm, user);

    let at_once = tokio::spawn(collect_on("events:huddle", huddle, GRACE / 2));
    let whole = tokio::spawn(collect_on("events:huddle", huddle, GRACE * 3));
    settle().await;
    send(&cm, &alive, user, leave_replacing(huddle, dead)).await;

    let at_once = at_once.await.expect("lifecycle task");
    assert_eq!(
        events_of(&at_once, "huddle.member_left", user).len(),
        1,
        "the socket the node has not closed yet does not keep the person in, got: {at_once:?}"
    );
    assert!(cm.huddle_redis_members(huddle).await.is_empty());

    close_socket(&cm, &dead, user).await;
    let whole = whole.await.expect("lifecycle task");
    assert_eq!(
        events_of(&whole, "huddle.member_left", user).len(),
        1,
        "the node closing the dead socket later is not a second leave, got: {whole:?}"
    );
    assert_eq!(
        staged_types(&staged(cm.db(), huddle).await),
        ["huddle.member_joined", "huddle.member_left"]
    );

    empty(&cm, huddle).await;
    forget_log(&cm, ws).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_dead_socket_a_leave_named_is_not_renewed_by_the_node_that_still_has_it(pool: PgPool) {
    let held = held_leaves_key();
    let slow = manager_holding_leaves(pool.clone(), GRACE, &held).await;
    let taking = manager_holding_leaves(pool.clone(), GRACE, &held).await;
    let _finishing = node(pool, GRACE, &held).await;
    let (user, ws, ch) = seed_member_in_channel(slow.db()).await;
    let huddle = seed_huddle(slow.db(), ws, Some(ch), user, None).await;
    forget_log(&slow, ws).await;
    let (dead, _still_open_on_the_node) = fake_conn(&slow, user);
    send(&slow, &dead, user, join(huddle)).await;
    let (alive, _alive_rx) = fake_conn(&taking, user);

    let at_once = tokio::spawn(collect_on("events:huddle", huddle, GRACE / 2));
    let whole = tokio::spawn(collect_on("events:huddle", huddle, GRACE * 3));
    settle().await;
    send(&taking, &alive, user, leave_replacing(huddle, dead)).await;

    let at_once = at_once.await.expect("lifecycle task");
    assert_eq!(
        events_of(&at_once, "huddle.member_left", user).len(),
        1,
        "leaving through another node than the dead socket's is told at once, got: {at_once:?}"
    );

    slow.huddle_redis_refresh_conn(&dead, user).await;
    assert!(
        taking.huddle_redis_members(huddle).await.is_empty(),
        "no heartbeat of the dead socket puts the person back"
    );
    close_socket(&slow, &dead, user).await;
    let whole = whole.await.expect("lifecycle task");
    assert_eq!(
        events_of(&whole, "huddle.member_left", user).len(),
        1,
        "got: {whole:?}"
    );

    empty(&slow, huddle).await;
    forget_log(&slow, ws).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_person_who_joins_again_after_leaving_past_a_dead_socket_stays_when_that_socket_closes(
    pool: PgPool,
) {
    let cm = node(pool, GRACE, &held_leaves_key()).await;
    let (user, ws, ch) = seed_member_in_channel(cm.db()).await;
    let huddle = seed_huddle(cm.db(), ws, Some(ch), user, None).await;
    forget_log(&cm, ws).await;
    let (dead, _still_open_on_the_node) = fake_conn(&cm, user);
    send(&cm, &dead, user, join(huddle)).await;
    let (alive, _alive_rx) = fake_conn(&cm, user);

    let lifecycle = tokio::spawn(collect_on("events:huddle", huddle, GRACE * 3));
    settle().await;
    send(&cm, &alive, user, leave_replacing(huddle, dead)).await;
    send(&cm, &alive, user, join_replacing(huddle, dead)).await;
    close_socket(&cm, &dead, user).await;

    let events = lifecycle.await.expect("lifecycle task");
    assert_eq!(
        events_of(&events, "huddle.member_left", user).len(),
        1,
        "the leave is told, and the dead socket closing after the join is not another, got: {events:?}"
    );
    assert_eq!(
        staged_types(&staged(cm.db(), huddle).await),
        [
            "huddle.member_joined",
            "huddle.member_left",
            "huddle.member_joined"
        ]
    );
    assert_eq!(cm.huddle_redis_members(huddle).await, vec![user]);

    empty(&cm, huddle).await;
    forget_log(&cm, ws).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_leave_that_names_a_dead_socket_keeps_a_person_who_is_in_the_huddle_through_another_socket(
    pool: PgPool,
) {
    let held = held_leaves_key();
    let slow = node(pool.clone(), GRACE, &held).await;
    let taking = manager_holding_leaves(pool, GRACE, &held).await;
    let (user, ws, ch) = seed_member_in_channel(slow.db()).await;
    let huddle = seed_huddle(slow.db(), ws, Some(ch), user, None).await;
    forget_log(&slow, ws).await;
    let (dead, _still_open_on_the_node) = fake_conn(&slow, user);
    send(&slow, &dead, user, join(huddle)).await;
    let (in_the_call, _in_the_call_rx) = fake_conn(&taking, user);
    send(&taking, &in_the_call, user, join(huddle)).await;
    let (alive, _alive_rx) = fake_conn(&taking, user);

    let lifecycle = tokio::spawn(collect_on("events:huddle", huddle, GRACE * 3));
    settle().await;
    send(&taking, &alive, user, leave_replacing(huddle, dead)).await;
    close_socket(&slow, &dead, user).await;

    let events = lifecycle.await.expect("lifecycle task");
    assert!(
        events_of(&events, "huddle.member_left", user).is_empty(),
        "the person is in the call on another device, got: {events:?}"
    );
    assert_eq!(taking.huddle_redis_members(huddle).await, vec![user]);

    empty(&slow, huddle).await;
    forget_log(&slow, ws).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_leave_that_names_another_persons_connection_takes_nothing_from_them(pool: PgPool) {
    let one = manager(pool.clone()).await;
    let other = manager(pool).await;
    let (person, ws, ch) = seed_member_in_channel(one.db()).await;
    let somebody_else = channel_member(one.db(), ws, ch).await;
    let huddle = seed_huddle(one.db(), ws, Some(ch), person, None).await;
    forget_log(&one, ws).await;
    let (named, _named_rx) = fake_conn(&one, person);
    send(&one, &named, person, join(huddle)).await;
    let (second, _second_rx) = fake_conn(&other, person);
    send(&other, &second, person, join(huddle)).await;

    let (theirs, _their_rx) = fake_conn(&other, somebody_else);
    send(&other, &theirs, somebody_else, join(huddle)).await;
    send(
        &other,
        &theirs,
        somebody_else,
        leave_replacing(huddle, named),
    )
    .await;
    one.huddle_redis_refresh_conn(&named, person).await;

    let lifecycle = tokio::spawn(collect_on(
        "events:huddle",
        huddle,
        Duration::from_millis(400),
    ));
    settle().await;
    send(&other, &second, person, leave(huddle)).await;
    let events = lifecycle.await.expect("lifecycle task");
    assert!(
        events_of(&events, "huddle.member_left", person).is_empty(),
        "the person is still in through the socket somebody else named, got: {events:?}"
    );
    assert!(other.huddle_redis_members(huddle).await.contains(&person));

    empty(&one, huddle).await;
    forget_log(&one, ws).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_leave_sent_again_on_the_next_socket_is_told_only_once(pool: PgPool) {
    let cm = node(pool, GRACE, &held_leaves_key()).await;
    let (user, ws, ch) = seed_member_in_channel(cm.db()).await;
    let huddle = seed_huddle(cm.db(), ws, Some(ch), user, None).await;
    forget_log(&cm, ws).await;
    let (first, _still_open_on_the_node) = fake_conn(&cm, user);
    send(&cm, &first, user, join(huddle)).await;

    let lifecycle = tokio::spawn(collect_on("events:huddle", huddle, GRACE * 3));
    settle().await;
    send(&cm, &first, user, leave(huddle)).await;
    let (next, _next_rx) = fake_conn(&cm, user);
    send(&cm, &next, user, leave_replacing(huddle, first)).await;
    close_socket(&cm, &first, user).await;

    let events = lifecycle.await.expect("lifecycle task");
    assert_eq!(
        events_of(&events, "huddle.member_left", user).len(),
        1,
        "the leave that had arrived is not told again, got: {events:?}"
    );
    assert_eq!(
        staged_types(&staged(cm.db(), huddle).await),
        ["huddle.member_joined", "huddle.member_left"]
    );

    forget_log(&cm, ws).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_leave_that_names_a_socket_writes_nothing_for_a_huddle_the_person_is_not_in(
    pool: PgPool,
) {
    let cm = manager(pool).await;
    let (person, ws, ch) = seed_member_in_channel(cm.db()).await;
    let outsider = channel_member(cm.db(), ws, ch).await;
    let huddle = seed_huddle(cm.db(), ws, Some(ch), person, None).await;
    forget_log(&cm, ws).await;
    let (conn, _rx) = fake_conn(&cm, outsider);

    send(
        &cm,
        &conn,
        outsider,
        leave_replacing(huddle, Uuid::new_v4()),
    )
    .await;

    let mut redis = cm.redis();
    let kept: i64 = redis::cmd("EXISTS")
        .arg(format!("huddle:{huddle}:replaced"))
        .query_async(&mut redis)
        .await
        .expect("ask Redis");
    assert_eq!(
        kept, 0,
        "nobody can fill Redis with sockets of huddles they are not in"
    );

    forget_log(&cm, ws).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_socket_the_node_drops_for_falling_behind_leaves_the_huddle_after_the_grace(
    pool: PgPool,
) {
    let cm = node(pool, GRACE, &held_leaves_key()).await;
    let (user, ws, ch) = seed_member_in_channel(cm.db()).await;
    let huddle = seed_huddle(cm.db(), ws, Some(ch), user, None).await;
    forget_log(&cm, ws).await;
    let (conn, _never_read) = fake_conn(&cm, user);
    send(&cm, &conn, user, join(huddle)).await;

    let during = tokio::spawn(collect_on("events:huddle", huddle, GRACE / 2));
    let whole = tokio::spawn(collect_on("events:huddle", huddle, GRACE * 3));
    settle().await;
    fall_behind(&cm, user).await;
    close_socket(&cm, &conn, user).await;

    let during = during.await.expect("lifecycle task");
    assert!(
        events_of(&during, "huddle.member_left", user).is_empty(),
        "the leave waits for the grace like that of any closed socket, got: {during:?}"
    );
    let whole = whole.await.expect("lifecycle task");
    assert_eq!(
        events_of(&whole, "huddle.member_left", user).len(),
        1,
        "a person the node stopped sending to does not stay listed, got: {whole:?}"
    );
    assert_eq!(
        staged_types(&staged(cm.db(), huddle).await),
        ["huddle.member_joined", "huddle.member_left"]
    );
    assert!(cm.huddle_redis_members(huddle).await.is_empty());

    forget_log(&cm, ws).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_socket_the_node_finds_broken_while_sending_leaves_the_huddle_after_the_grace(
    pool: PgPool,
) {
    let cm = node(pool, GRACE, &held_leaves_key()).await;
    let (user, ws, ch) = seed_member_in_channel(cm.db()).await;
    let huddle = seed_huddle(cm.db(), ws, Some(ch), user, None).await;
    forget_log(&cm, ws).await;
    let (conn, _) = join_on_a_new_socket(&cm, huddle, user).await;

    let lifecycle = tokio::spawn(collect_on("events:huddle", huddle, GRACE * 3));
    settle().await;
    cm.send_to_user(crate::connection_manager::Audience::Everyone, user, "{}")
        .await;
    close_socket(&cm, &conn, user).await;

    let events = lifecycle.await.expect("lifecycle task");
    assert_eq!(
        events_of(&events, "huddle.member_left", user).len(),
        1,
        "a socket whose writer is gone ends like any other, got: {events:?}"
    );
    assert!(cm.huddle_redis_members(huddle).await.is_empty());

    forget_log(&cm, ws).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_person_back_within_the_grace_after_the_node_dropped_their_socket_never_left(
    pool: PgPool,
) {
    let cm = node(pool, GRACE, &held_leaves_key()).await;
    let (user, ws, ch) = seed_member_in_channel(cm.db()).await;
    let huddle = seed_huddle(cm.db(), ws, Some(ch), user, None).await;
    forget_log(&cm, ws).await;
    let (dropped, _never_read) = fake_conn(&cm, user);
    send(&cm, &dropped, user, join(huddle)).await;

    let lifecycle = tokio::spawn(collect_on("events:huddle", huddle, GRACE * 3));
    settle().await;
    fall_behind(&cm, user).await;
    close_socket(&cm, &dropped, user).await;
    let (back, mut back_rx) = fake_conn(&cm, user);
    send(&cm, &back, user, join_replacing(huddle, dropped)).await;
    assert!(frame_types(&mut back_rx).contains(&"huddle.members".to_string()));

    let events = lifecycle.await.expect("lifecycle task");
    assert!(
        events_of(&events, "huddle.member_left", user).is_empty(),
        "nobody is told the person left, got: {events:?}"
    );
    assert_eq!(
        staged_types(&staged(cm.db(), huddle).await),
        ["huddle.member_joined"],
        "the call record holds neither a leave nor a second join"
    );
    assert_eq!(cm.huddle_redis_members(huddle).await, vec![user]);

    empty(&cm, huddle).await;
    forget_log(&cm, ws).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_socket_the_node_dropped_leaves_at_once_when_redis_refuses_to_hold_the_leave(
    pool: PgPool,
) {
    let cm = std::sync::Arc::new(crate::connection_manager::ConnectionManager::new(
        pool,
        refusing_redis().await,
    ));
    let (user, ws, ch) = seed_member_in_channel(cm.db()).await;
    let huddle = seed_huddle(cm.db(), ws, Some(ch), user, None).await;
    let (conn, _never_read) = fake_conn(&cm, user);
    send(&cm, &conn, user, join(huddle)).await;

    fall_behind(&cm, user).await;
    close_socket(&cm, &conn, user).await;

    assert_eq!(
        staged_types(&staged(cm.db(), huddle).await),
        ["huddle.member_joined", "huddle.member_left"]
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_node_that_shuts_down_holds_one_leave_for_a_socket_it_had_dropped(pool: PgPool) {
    let held = held_leaves_key();
    let stopping = manager_holding_leaves(pool.clone(), GRACE, &held).await;
    let (user, ws, ch) = seed_member_in_channel(stopping.db()).await;
    let huddle = seed_huddle(stopping.db(), ws, Some(ch), user, None).await;
    forget_log(&stopping, ws).await;
    let (dropped, _never_read) = fake_conn(&stopping, user);
    send(&stopping, &dropped, user, join(huddle)).await;

    let lifecycle = tokio::spawn(collect_on("events:huddle", huddle, GRACE * 3));
    settle().await;
    fall_behind(&stopping, user).await;
    assert_eq!(
        crate::ws_handler::hold_huddles_for_shutdown(&stopping).await,
        1,
        "the socket is still the node's to end until its task has ended it"
    );
    close_socket(&stopping, &dropped, user).await;
    let finishing = node(pool, GRACE, &held).await;

    let events = lifecycle.await.expect("lifecycle task");
    assert_eq!(
        events_of(&events, "huddle.member_left", user).len(),
        1,
        "the shutdown and the close of the same socket are one leave, got: {events:?}"
    );
    assert_eq!(
        staged_types(&staged(finishing.db(), huddle).await),
        ["huddle.member_joined", "huddle.member_left"]
    );
    assert!(finishing.huddle_redis_members(huddle).await.is_empty());

    forget_log(&finishing, ws).await;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_client_that_stops_reading_is_closed_by_the_node_and_leaves_the_huddle_after_the_grace(
    pool: PgPool,
) {
    let cm = node(pool, GRACE, &held_leaves_key()).await;
    let (user, ws, ch) = seed_member_in_channel(cm.db()).await;
    let huddle = seed_huddle(cm.db(), ws, Some(ch), user, None).await;
    forget_log(&cm, ws).await;
    let mut socket = open_socket(serve(cm.clone()).await, user).await;
    say(&mut socket, &join(huddle)).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        while cm.huddle_sockets_local(user, huddle).is_empty() {
            settle().await;
        }
    })
    .await
    .expect("the join reaches the node");

    let lifecycle = tokio::spawn(collect_on("events:huddle", huddle, GRACE * 3));
    settle().await;
    fall_behind(&cm, user).await;

    assert!(
        closed_by_the_gateway(&mut socket, GRACE).await,
        "the node closes the socket it stopped sending to instead of keeping it open and deaf"
    );
    let events = lifecycle.await.expect("lifecycle task");
    assert_eq!(
        events_of(&events, "huddle.member_left", user).len(),
        1,
        "got: {events:?}"
    );
    assert!(cm.huddle_redis_members(huddle).await.is_empty());

    forget_log(&cm, ws).await;
}
