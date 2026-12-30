use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::http::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use super::common::*;
use crate::notifications::consumer::notify_message;
use crate::notifications::models::{NotificationData, NotificationType, NotifyLevel};
use crate::push::sender::{PushSender, VapidKeys};
use crate::state::AppState;

/// RFC 8291's example subscription keys. They are a published test vector, not a
/// secret, and they are a real point on the curve -- an invented `p256dh` fails
/// in the encryption step rather than in the assertion.
const UA_PUBLIC: &str =
    "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4";
const UA_AUTH: &str = "BTBZMqHH6r4Tts7J_aSIgg";
const TEST_VAPID_PRIVATE: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8";

struct FakePushService {
    address: String,
    hits: Arc<AtomicUsize>,
}

/// A push service that records what reached it. The alternative -- asserting on
/// a mock of our own sender -- would prove the code called itself.
async fn fake_push_service(status: StatusCode) -> FakePushService {
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();

    let app = axum::Router::new().fallback(move || {
        let counter = counter.clone();
        async move {
            counter.fetch_add(1, Ordering::SeqCst);
            status
        }
    });

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a port for the fake push service");
    let address = format!("http://{}", listener.local_addr().expect("local addr"));
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    FakePushService { address, hits }
}

fn sender_for(state: &AppState) -> PushSender {
    PushSender::new(
        state.push_repo.clone(),
        VapidKeys {
            public_key: "test-public".into(),
            private_key: TEST_VAPID_PRIVATE.into(),
            subject: "mailto:ops@test.local".into(),
        },
        crate::push::relay::RelayTarget {
            url: String::new(),
            key: String::new(),
        },
    )
}

async fn join_channel(state: &AppState, ch_id: Uuid, user_id: Uuid) {
    state
        .workspace_service
        .repo()
        .add_channel_member(
            ch_id,
            user_id,
            &crate::workspace::models::ChannelRole::Member,
        )
        .await
        .expect("add the user to the channel");
}

async fn queue_due(state: &AppState, user_id: Uuid, workspace_id: Uuid, direct: bool) -> Uuid {
    let message_id = Uuid::new_v4();
    let kind = if direct {
        NotificationType::Dm
    } else {
        NotificationType::Mention
    };
    state
        .notification_repo
        .create(
            user_id,
            workspace_id,
            &kind,
            None,
            &NotificationData {
                message_id: Some(message_id),
                ..Default::default()
            },
        )
        .await
        .expect("an unread notification");
    sqlx::query(
        "INSERT INTO pending_mention_emails \
           (user_id, workspace_id, message_id, sender_name, channel_name, direct, created_at) \
         VALUES ($1, $2, $3, 'Ana', 'general', $4, NOW() - INTERVAL '10 minutes')",
    )
    .bind(user_id)
    .bind(workspace_id)
    .bind(message_id)
    .bind(direct)
    .execute(&state.pool)
    .await
    .expect("queue a due digest");
    message_id
}

async fn mention_emails_on(state: &AppState, workspace_id: Uuid, user_id: Uuid) {
    state
        .notification_repo
        .set_mention_emails(workspace_id, user_id, true)
        .await
        .expect("turn mention emails on");
}

async fn pending_for(state: &AppState, user_id: Uuid) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM pending_mention_emails WHERE user_id = $1")
        .bind(user_id)
        .fetch_one(&state.pool)
        .await
        .expect("count")
}

async fn subscribe(state: &AppState, user_id: Uuid, endpoint: &str) {
    state
        .push_repo
        .upsert(user_id, endpoint, UA_PUBLIC, UA_AUTH, Some("Firefox"))
        .await
        .expect("store a subscription");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_browser_registers_once_however_often_it_re_subscribes(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (_id, _email, token) = seed_and_login(&app, &state, "push", false).await;

    let body = json!({
        "endpoint": "https://push.example.test/abc",
        "keys": { "p256dh": UA_PUBLIC, "auth": UA_AUTH },
        "user_agent": "Firefox"
    });

    let (status, first) = send(
        &app,
        "POST",
        "/api/v1/push/subscriptions",
        Some(&token),
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{first:?}");

    let (status, again) = send(
        &app,
        "POST",
        "/api/v1/push/subscriptions",
        Some(&token),
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        again["id"], first["id"],
        "the same endpoint is the same device, not a second one"
    );

    let (status, listed) = send(
        &app,
        "GET",
        "/api/v1/push/subscriptions/list",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(listed["data"].as_array().expect("data").len(), 1);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_subscription_needs_a_real_endpoint_and_a_session(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (_id, _email, token) = seed_and_login(&app, &state, "push", false).await;

    let (status, _) = send(
        &app,
        "POST",
        "/api/v1/push/subscriptions",
        Some(&token),
        Some(json!({ "endpoint": "http://push.example.test/abc", "keys": { "p256dh": UA_PUBLIC, "auth": UA_AUTH } })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "push endpoints are https"
    );

    let (status, _) = send(
        &app,
        "POST",
        "/api/v1/push/subscriptions",
        Some(&token),
        Some(json!({ "endpoint": "https://push.example.test/abc", "keys": { "p256dh": "", "auth": "" } })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    let (status, _) = send(
        &app,
        "POST",
        "/api/v1/push/subscriptions",
        None,
        Some(json!({ "endpoint": "https://push.example.test/abc", "keys": { "p256dh": UA_PUBLIC, "auth": UA_AUTH } })),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn unsubscribing_only_removes_your_own_device(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (mine, _, my_token) = seed_and_login(&app, &state, "push-mine", false).await;
    let (theirs, _, _) = seed_and_login(&app, &state, "push-theirs", false).await;

    subscribe(&state, mine, "https://push.example.test/mine").await;
    subscribe(&state, theirs, "https://push.example.test/theirs").await;

    let (status, _) = send(
        &app,
        "DELETE",
        "/api/v1/push/subscriptions",
        Some(&my_token),
        Some(json!({ "endpoint": "https://push.example.test/theirs" })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "deleting somebody else's is a no-op"
    );
    assert_eq!(
        state
            .push_repo
            .list_for_user(theirs)
            .await
            .expect("list")
            .len(),
        1,
        "their device is still registered"
    );

    let (status, _) = send(
        &app,
        "DELETE",
        "/api/v1/push/subscriptions",
        Some(&my_token),
        Some(json!({ "endpoint": "https://push.example.test/mine" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(state
        .push_repo
        .list_for_user(mine)
        .await
        .expect("list")
        .is_empty());
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_mention_reaches_every_registered_device(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (author, _, author_token) = seed_and_login(&app, &state, "push-author", false).await;
    let (target, _, _) = seed_and_login(&app, &state, "push-target", false).await;
    let ws_id = seed_workspace(&state, author, "Push WS").await;
    add_ws_member(&state, ws_id, target, "member").await;
    let ch_id = seed_channel(&state, ws_id, author, "pushes", false).await;
    join_channel(&state, ch_id, target).await;
    let _ = author_token;

    let service = fake_push_service(StatusCode::CREATED).await;
    subscribe(&state, target, &format!("{}/push/laptop", service.address)).await;
    subscribe(&state, target, &format!("{}/push/phone", service.address)).await;

    let mut conn = state.redis.clone();
    notify_message(
        &state,
        &state.notification_repo,
        &sender_for(&state),
        &mut conn,
        Uuid::new_v4(),
        &json!({
            "user_id": author.to_string(),
            "workspace_id": ws_id.to_string(),
            "channel_id": ch_id.to_string(),
            "id": seed_message(&state, ch_id, author, "look at this @target").await,
            "content": "look at this @target",
            "mentioned_user_ids": [target.to_string()],
        }),
    )
    .await;

    assert_eq!(
        service.hits.load(Ordering::SeqCst),
        2,
        "one request per device, not one per person"
    );
    let stored = state.push_repo.list_for_user(target).await.expect("list");
    assert!(
        stored.iter().all(|s| s.last_used_at.is_some()),
        "a delivered device records that it was used"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn nothing_is_pushed_under_dnd_a_mute_or_an_active_session(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (author, _, _) = seed_and_login(&app, &state, "push-author", false).await;
    let (target, _, _) = seed_and_login(&app, &state, "push-target", false).await;
    let ws_id = seed_workspace(&state, author, "Quiet WS").await;
    add_ws_member(&state, ws_id, target, "member").await;
    let ch_id = seed_channel(&state, ws_id, author, "quiet", false).await;
    join_channel(&state, ch_id, target).await;
    state
        .workspace_service
        .repo()
        .add_channel_member(
            ch_id,
            target,
            &crate::workspace::models::ChannelRole::Member,
        )
        .await
        .expect("add the target to the channel");

    let service = fake_push_service(StatusCode::CREATED).await;
    subscribe(&state, target, &format!("{}/push/laptop", service.address)).await;

    let event = json!({
        "user_id": author.to_string(),
        "workspace_id": ws_id.to_string(),
        "channel_id": ch_id.to_string(),
        "id": seed_message(&state, ch_id, author, "quiet please @target").await,
        "content": "quiet please @target",
        "mentioned_user_ids": [target.to_string()],
    });
    let mut conn = state.redis.clone();

    sqlx::query("UPDATE channel_members SET muted = TRUE WHERE channel_id = $1 AND user_id = $2")
        .bind(ch_id)
        .bind(target)
        .execute(&state.pool)
        .await
        .expect("mute the channel");
    notify_message(
        &state,
        &state.notification_repo,
        &sender_for(&state),
        &mut conn,
        Uuid::new_v4(),
        &event,
    )
    .await;
    assert_eq!(
        service.hits.load(Ordering::SeqCst),
        0,
        "a muted channel is silent"
    );

    sqlx::query("UPDATE channel_members SET muted = FALSE WHERE channel_id = $1 AND user_id = $2")
        .bind(ch_id)
        .bind(target)
        .execute(&state.pool)
        .await
        .expect("unmute");
    state
        .notification_repo
        .set_dnd(
            ws_id,
            target,
            Some(chrono::Utc::now() + chrono::Duration::hours(1)),
        )
        .await
        .expect("set dnd");
    notify_message(
        &state,
        &state.notification_repo,
        &sender_for(&state),
        &mut conn,
        Uuid::new_v4(),
        &event,
    )
    .await;
    assert_eq!(
        service.hits.load(Ordering::SeqCst),
        0,
        "do not disturb means do not disturb"
    );

    state
        .notification_repo
        .set_dnd(ws_id, target, None)
        .await
        .expect("clear dnd");
    let expires_at = chrono::Utc::now().timestamp() + 60;
    let _: () = redis::AsyncCommands::hset(
        &mut conn,
        format!("active:user:{target}"),
        Uuid::new_v4().to_string(),
        expires_at,
    )
    .await
    .expect("mark them active");
    notify_message(
        &state,
        &state.notification_repo,
        &sender_for(&state),
        &mut conn,
        Uuid::new_v4(),
        &event,
    )
    .await;
    assert_eq!(
        service.hits.load(Ordering::SeqCst),
        0,
        "somebody looking at the message does not need it on their phone too"
    );

    let _: () = redis::AsyncCommands::del(&mut conn, format!("active:user:{target}"))
        .await
        .expect("clear activity");
    notify_message(
        &state,
        &state.notification_repo,
        &sender_for(&state),
        &mut conn,
        Uuid::new_v4(),
        &event,
    )
    .await;
    assert_eq!(
        service.hits.load(Ordering::SeqCst),
        1,
        "with nothing suppressing it, it goes out"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn after_leaving_a_workspace_the_push_badge_agrees_with_the_app(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner, _, _) = seed_and_login(&app, &state, "badge-owner", false).await;
    let (target, _, target_token) = seed_and_login(&app, &state, "badge-target", false).await;
    let kept = seed_workspace(&state, owner, "Kept WS").await;
    let left = seed_workspace(&state, owner, "Left WS").await;
    for ws_id in [kept, left] {
        add_ws_member(&state, ws_id, target, "member").await;
        state
            .notification_repo
            .create(
                target,
                ws_id,
                &NotificationType::Mention,
                None,
                &NotificationData {
                    message_id: Some(Uuid::new_v4()),
                    ..Default::default()
                },
            )
            .await
            .expect("an unread notification");
    }

    let (status, _) = send(
        &app,
        "DELETE",
        &format!("/api/v1/workspaces/{left}/members/{target}"),
        Some(&target_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = send(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{kept}/notifications/unread-count"),
        Some(&target_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let in_app = body["unread_count"].as_i64().expect("unread_count");
    let badge = state
        .notification_repo
        .unread_count_everywhere(target)
        .await
        .expect("badge");
    assert_eq!(in_app, 1);
    assert_eq!(badge, in_app, "the phone counts what the app counts");
}

/// `410 Gone` is the only reliable signal that a subscription is dead, and a
/// dead subscription that is never pruned is a request per notification forever.
#[test_macros::db_test(migrations = "../migrations")]
async fn a_subscription_the_service_calls_gone_is_dropped(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (_author, _, _) = seed_and_login(&app, &state, "push-author", false).await;
    let (target, _, _) = seed_and_login(&app, &state, "push-target", false).await;

    let service = fake_push_service(StatusCode::GONE).await;
    subscribe(&state, target, &format!("{}/push/stale", service.address)).await;

    sender_for(&state)
        .send_to_user(
            target,
            &crate::push::sender::PushPayload {
                title: "You were mentioned".into(),
                body: "hello".into(),
                workspace_id: None,
                channel_id: None,
                message_id: None,
                thread_parent_id: None,
                badge_count: 1,
            },
        )
        .await;

    assert_eq!(service.hits.load(Ordering::SeqCst), 1);
    assert!(
        state
            .push_repo
            .list_for_user(target)
            .await
            .expect("list")
            .is_empty(),
        "the dead subscription is gone"
    );
}

/// The last branch: no socket, no device that could be woken. Before this, the
/// mention waited until they next opened the app.
#[sqlx::test(migrations = "../migrations")]
async fn a_mention_that_reached_nobody_is_queued_for_email(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (author, _, _) = seed_and_login(&app, &state, "mail-author", false).await;
    let (target, _, _) = seed_and_login(&app, &state, "mail-target", false).await;
    let ws_id = seed_workspace(&state, author, "Mail WS").await;
    add_ws_member(&state, ws_id, target, "member").await;
    let ch_id = seed_channel(&state, ws_id, author, "quiet", false).await;
    join_channel(&state, ch_id, target).await;
    mention_emails_on(&state, ws_id, target).await;

    let mut conn = state.redis.clone();
    let event = json!({
        "user_id": author.to_string(),
        "workspace_id": ws_id.to_string(),
        "channel_id": ch_id.to_string(),
        "id": seed_message(&state, ch_id, author, "are you there @target").await,
        "content": "are you there @target",
        "mentioned_user_ids": [target.to_string()],
    });

    notify_message(
        &state,
        &state.notification_repo,
        &sender_for(&state),
        &mut conn,
        Uuid::new_v4(),
        &event,
    )
    .await;

    let queued: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pending_mention_emails WHERE user_id = $1 AND workspace_id = $2",
    )
    .bind(target)
    .bind(ws_id)
    .fetch_one(&state.pool)
    .await
    .expect("count");
    assert_eq!(
        queued, 1,
        "with nothing else able to reach them, an email is queued"
    );
}

#[sqlx::test(migrations = "../migrations")]
async fn a_push_does_not_cancel_the_email_and_a_redelivery_queues_it_once(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (author, _, _) = seed_and_login(&app, &state, "mail-author", false).await;
    let (target, _, _) = seed_and_login(&app, &state, "mail-target", false).await;
    let ws_id = seed_workspace(&state, author, "Mail WS").await;
    add_ws_member(&state, ws_id, target, "member").await;
    let ch_id = seed_channel(&state, ws_id, author, "quiet", false).await;
    join_channel(&state, ch_id, target).await;
    mention_emails_on(&state, ws_id, target).await;

    let service = fake_push_service(StatusCode::CREATED).await;
    subscribe(&state, target, &format!("{}/push/laptop", service.address)).await;

    let message_id = seed_message(&state, ch_id, author, "ping @target").await;
    let event = json!({
        "user_id": author.to_string(),
        "workspace_id": ws_id.to_string(),
        "channel_id": ch_id.to_string(),
        "id": message_id.to_string(),
        "content": "ping @target",
        "mentioned_user_ids": [target.to_string()],
    });
    let mut conn = state.redis.clone();
    for _ in 0..2 {
        notify_message(
            &state,
            &state.notification_repo,
            &sender_for(&state),
            &mut conn,
            Uuid::new_v4(),
            &event,
        )
        .await;
    }

    assert!(
        service.hits.load(Ordering::SeqCst) >= 1,
        "the push went out"
    );
    assert_eq!(
        pending_for(&state, target).await,
        1,
        "a push accepted is not a push seen, and the redelivery is the same mention"
    );

    sqlx::query("UPDATE pending_mention_emails SET created_at = NOW() - INTERVAL '10 minutes'")
        .execute(&state.pool)
        .await
        .expect("age the queue");
    assert_eq!(crate::notifications::email::flush_due(&state).await, 1);
    assert_eq!(
        crate::notifications::email::flush_due(&state).await,
        0,
        "once"
    );

    let body: String = sqlx::query_scalar(
        "SELECT text_body FROM outbound_emails ORDER BY created_at DESC LIMIT 1",
    )
    .fetch_one(&state.pool)
    .await
    .expect("email");
    assert!(
        body.contains(&format!("/app/{ws_id}/{ch_id}/{message_id}")),
        "the link names the workspace and the message: {body}"
    );
}

#[sqlx::test(migrations = "../migrations")]
async fn mention_emails_are_off_until_somebody_turns_them_on(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (author, _, _) = seed_and_login(&app, &state, "mail-author", false).await;
    let (target, _, target_token) = seed_and_login(&app, &state, "mail-target", false).await;
    let ws_id = seed_workspace(&state, author, "Mail WS").await;
    add_ws_member(&state, ws_id, target, "member").await;
    let ch_id = seed_channel(&state, ws_id, author, "quiet", false).await;
    join_channel(&state, ch_id, target).await;

    let (status, body) = send(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{ws_id}/notifications/email"),
        Some(&target_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["mention_emails"], json!(false), "off by default");

    let mut conn = state.redis.clone();
    notify_message(
        &state,
        &state.notification_repo,
        &sender_for(&state),
        &mut conn,
        Uuid::new_v4(),
        &json!({
            "user_id": author.to_string(),
            "workspace_id": ws_id.to_string(),
            "channel_id": ch_id.to_string(),
            "id": seed_message(&state, ch_id, author, "hello @target").await,
            "content": "hello @target",
            "mentioned_user_ids": [target.to_string()],
        }),
    )
    .await;

    let queued: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM pending_mention_emails WHERE user_id = $1")
            .bind(target)
            .fetch_one(&state.pool)
            .await
            .expect("count");
    assert_eq!(queued, 0);
}

#[sqlx::test(migrations = "../migrations")]
async fn a_mention_read_inside_the_window_is_never_emailed(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (author, _, _) = seed_and_login(&app, &state, "mail-author", false).await;
    let (target, _, _) = seed_and_login(&app, &state, "mail-target", false).await;
    let ws_id = seed_workspace(&state, author, "Mail WS").await;
    add_ws_member(&state, ws_id, target, "member").await;

    let read = queue_due(&state, target, ws_id, false).await;
    queue_due(&state, target, ws_id, false).await;
    sqlx::query("UPDATE notifications SET is_read = TRUE WHERE data ->> 'message_id' = $1")
        .bind(read.to_string())
        .execute(&state.pool)
        .await
        .expect("read one");

    assert_eq!(crate::notifications::email::flush_due(&state).await, 1);
    let subject: String =
        sqlx::query_scalar("SELECT subject FROM outbound_emails ORDER BY created_at DESC LIMIT 1")
            .fetch_one(&state.pool)
            .await
            .expect("email");
    assert_eq!(
        subject, "You were mentioned in Mail WS",
        "only the unread one is counted"
    );
    assert_eq!(pending_for(&state, target).await, 0);

    let all_read = queue_due(&state, target, ws_id, false).await;
    sqlx::query("UPDATE notifications SET is_read = TRUE WHERE data ->> 'message_id' = $1")
        .bind(all_read.to_string())
        .execute(&state.pool)
        .await
        .expect("read it");
    assert_eq!(
        crate::notifications::email::flush_due(&state).await,
        0,
        "nothing left unread, nothing sent"
    );
    assert_eq!(
        pending_for(&state, target).await,
        0,
        "and the queue is cleared rather than retried forever"
    );
}

#[sqlx::test(migrations = "../migrations")]
async fn an_open_tab_nobody_is_using_does_not_swallow_the_push(pool: PgPool) {
    let s = scene(pool).await;
    let mut conn = s.state.redis.clone();
    let now = chrono::Utc::now().timestamp();
    let _: () = redis::AsyncCommands::zadd(
        &mut conn,
        format!("presence:ws:{}", s.ws_id),
        s.target.to_string(),
        now + 60,
    )
    .await
    .expect("a socket is open");

    assert_eq!(
        s.post(s.ch_id, "idle?", true, None).await,
        1,
        "idle: pushed"
    );

    let active = format!("active:user:{}", s.target);
    let _: () =
        redis::AsyncCommands::hset(&mut conn, &active, Uuid::new_v4().to_string(), now + 60)
            .await
            .expect("a session reports itself active");
    assert_eq!(
        s.post(s.ch_id, "active?", true, None).await,
        0,
        "active: held"
    );

    let _: () = redis::AsyncCommands::del(&mut conn, &active)
        .await
        .expect("clear");
    let _: () = redis::AsyncCommands::hset(&mut conn, &active, Uuid::new_v4().to_string(), now - 1)
        .await
        .expect("a session whose report lapsed");
    assert_eq!(
        s.post(s.ch_id, "lapsed?", true, None).await,
        1,
        "lapsed: pushed"
    );

    let _: () = redis::AsyncCommands::del(&mut conn, &active)
        .await
        .expect("clear");
    let _: () = redis::AsyncCommands::del(&mut conn, format!("presence:ws:{}", s.ws_id))
        .await
        .expect("clear presence");
}

struct Scene {
    app: axum::Router,
    state: Arc<AppState>,
    author: Uuid,
    author_token: String,
    target: Uuid,
    ws_id: Uuid,
    ch_id: Uuid,
    service: FakePushService,
}

async fn scene(pool: PgPool) -> Scene {
    let (app, state) = app_and_state(pool).await;
    let (author, _, author_token) = seed_and_login(&app, &state, "level-author", false).await;
    let (target, _, _) = seed_and_login(&app, &state, "level-target", false).await;
    let ws_id = seed_workspace(&state, author, "Levels WS").await;
    add_ws_member(&state, ws_id, target, "member").await;
    let ch_id = seed_channel(&state, ws_id, author, "levels", false).await;
    join_channel(&state, ch_id, target).await;
    mention_emails_on(&state, ws_id, target).await;
    let service = fake_push_service(StatusCode::CREATED).await;
    subscribe(&state, target, &format!("{}/push/phone", service.address)).await;
    Scene {
        app,
        state,
        author,
        author_token,
        target,
        ws_id,
        ch_id,
        service,
    }
}

impl Scene {
    async fn post(
        &self,
        channel_id: Uuid,
        content: &str,
        mention: bool,
        thread: Option<Uuid>,
    ) -> usize {
        let before = self.service.hits.load(Ordering::SeqCst);
        let mentioned: Vec<String> = if mention {
            vec![self.target.to_string()]
        } else {
            Vec::new()
        };
        let mut conn = self.state.redis.clone();
        notify_message(
            &self.state,
            &self.state.notification_repo,
            &sender_for(&self.state),
            &mut conn,
            Uuid::new_v4(),
            &json!({
                "user_id": self.author.to_string(),
                "workspace_id": self.ws_id.to_string(),
                "channel_id": channel_id.to_string(),
                "id": seed_message(&self.state, channel_id, self.author, content).await,
                "thread_parent_id": thread.map(|t| t.to_string()),
                "content": content,
                "mentioned_user_ids": mentioned,
            }),
        )
        .await;
        self.service.hits.load(Ordering::SeqCst) - before
    }

    async fn reply_also_in_channel(&self, root: Uuid) -> usize {
        let before = self.service.hits.load(Ordering::SeqCst);
        let mut conn = self.state.redis.clone();
        notify_message(
            &self.state,
            &self.state.notification_repo,
            &sender_for(&self.state),
            &mut conn,
            Uuid::new_v4(),
            &json!({
                "user_id": self.author.to_string(),
                "workspace_id": self.ws_id.to_string(),
                "channel_id": self.ch_id.to_string(),
                "id": seed_message(&self.state, self.ch_id, self.author, "shipping it").await,
                "thread_parent_id": root.to_string(),
                "content": "shipping it",
                "metadata": { "also_in_channel": true },
                "mentioned_user_ids": [],
            }),
        )
        .await;
        self.service.hits.load(Ordering::SeqCst) - before
    }

    async fn set_level(&self, channel_id: Uuid, level: Option<NotifyLevel>) {
        self.state
            .notification_repo
            .set_channel_level(channel_id, self.target, level)
            .await
            .expect("set level")
            .expect("the target is a member");
    }

    async fn keywords(&self, user_id: Uuid, keywords: &[&str]) {
        let keywords: Vec<String> = keywords.iter().map(|k| k.to_string()).collect();
        self.state
            .notification_repo
            .set_keywords(self.ws_id, user_id, &keywords)
            .await
            .expect("keywords");
    }

    async fn activity(&self) -> Vec<String> {
        sqlx::query_scalar("SELECT notification_type::text FROM notifications WHERE user_id = $1 ORDER BY created_at")
            .bind(self.target)
            .fetch_all(&self.state.pool)
            .await
            .expect("notifications")
    }

    async fn direct_conversation(&self) -> Uuid {
        let (status, body) = send(
            &self.app,
            "POST",
            &format!("/api/v1/workspaces/{}/conversations", self.ws_id),
            Some(&self.author_token),
            Some(json!({ "participant_ids": [self.target] })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body:?}");
        body["id"].as_str().expect("id").parse().expect("uuid")
    }
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_calendar_reminder_is_pushed_but_never_emailed(pool: PgPool) {
    let s = scene(pool).await;
    let dm = s.direct_conversation().await;
    let mut conn = s.state.redis.clone();
    let mut sent = Vec::new();
    for (content, purpose) in [
        ("Standup starts in 1 minute", "reminder"),
        ("You have 3 events today", "agenda"),
    ] {
        let id = seed_message(&s.state, dm, s.author, content).await;
        sent.push(id);
        notify_message(
            &s.state,
            &s.state.notification_repo,
            &sender_for(&s.state),
            &mut conn,
            Uuid::new_v4(),
            &json!({
                "user_id": s.author.to_string(),
                "workspace_id": s.ws_id.to_string(),
                "channel_id": dm.to_string(),
                "id": id.to_string(),
                "content": content,
                "metadata": { "calendar": purpose },
                "mentioned_user_ids": [],
            }),
        )
        .await;
    }

    assert_eq!(s.service.hits.load(Ordering::SeqCst), 2, "both are pushed");
    assert_eq!(s.activity().await, vec!["dm".to_string(), "dm".to_string()]);
    let emailed: Vec<Uuid> =
        sqlx::query_scalar("SELECT message_id FROM pending_mention_emails WHERE user_id = $1")
            .bind(s.target)
            .fetch_all(&s.state.pool)
            .await
            .expect("queued");
    assert_eq!(
        emailed,
        vec![sent[1]],
        "a reminder is over by the time an email would arrive; the agenda is not"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_failed_lookup_notifies_nobody_until_the_event_is_tried_again(pool: PgPool) {
    use crate::notifications::consumer::handle;

    let s = scene(pool).await;
    let reply = shared_events::Event::new(
        "message.created",
        json!({
            "user_id": s.author,
            "workspace_id": s.ws_id,
            "channel_id": s.ch_id,
            "id": seed_message(&s.state, s.ch_id, s.author, "deploy").await,
            "thread_parent_id": Uuid::new_v4(),
            "content": "deploy",
            "mentioned_user_ids": [s.target],
        }),
    );
    let mut mention = reply.clone();
    mention.payload["thread_parent_id"] = json!(null);
    let assigned = shared_events::Event::new(
        "list.assigned",
        json!({
            "workspace_id": s.ws_id,
            "channel_id": s.ch_id,
            "list_id": Uuid::new_v4(),
            "item_id": Uuid::new_v4(),
            "actor_id": s.author,
            "assignee_ids": [s.target],
        }),
    );
    let push = sender_for(&s.state);
    let mut conn = s.state.redis.clone();

    for (table, event) in [
        ("channel_members", &reply),
        ("thread_follows", &reply),
        ("notification_keywords", &reply),
        ("messages", &mention),
        ("channel_members", &assigned),
    ] {
        let handled = without_table(
            &s.state,
            table,
            handle(
                &s.state,
                &s.state.notification_repo,
                &push,
                &mut conn,
                event,
            ),
        )
        .await;
        assert!(!handled, "{}: {table}", event.event_type);
    }
    assert_eq!(s.service.hits.load(Ordering::SeqCst), 0);
    assert!(s.activity().await.is_empty());

    for event in [&reply, &assigned] {
        assert!(
            handle(
                &s.state,
                &s.state.notification_repo,
                &push,
                &mut conn,
                event
            )
            .await,
            "{}",
            event.event_type
        );
    }
    assert_eq!(s.service.hits.load(Ordering::SeqCst), 2);
    assert_eq!(s.activity().await, ["mention", "list"]);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_message_deleted_before_the_retry_notifies_nobody(pool: PgPool) {
    use crate::notifications::consumer::handle;

    let s = scene(pool).await;
    let id = seed_message(&s.state, s.ch_id, s.author, "oops").await;
    let event = shared_events::Event::new(
        "message.created",
        json!({
            "user_id": s.author,
            "workspace_id": s.ws_id,
            "channel_id": s.ch_id,
            "id": id,
            "content": "oops",
            "mentioned_user_ids": [s.target],
        }),
    );
    let push = sender_for(&s.state);
    let mut conn = s.state.redis.clone();
    let repo = &s.state.notification_repo;

    let handled = without_table(
        &s.state,
        "channel_members",
        handle(&s.state, repo, &push, &mut conn, &event),
    )
    .await;
    assert!(!handled);
    s.state
        .message_repo
        .soft_delete_message(id)
        .await
        .expect("delete");

    assert!(
        handle(&s.state, repo, &push, &mut conn, &event).await,
        "there is nothing left to tell anybody about"
    );
    assert_eq!(s.service.hits.load(Ordering::SeqCst), 0);
    assert!(s.activity().await.is_empty());
    assert_eq!(pending_for(&s.state, s.target).await, 0);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn each_level_decides_what_reaches_the_phone(pool: PgPool) {
    let s = scene(pool).await;
    let cases = [
        (NotifyLevel::All, false, 1),
        (NotifyLevel::All, true, 1),
        (NotifyLevel::Mentions, false, 0),
        (NotifyLevel::Mentions, true, 1),
        (NotifyLevel::Nothing, false, 0),
        (NotifyLevel::Nothing, true, 0),
    ];
    for (level, mention, expected) in cases {
        s.set_level(s.ch_id, Some(level)).await;
        assert_eq!(
            s.post(s.ch_id, "standup in five", mention, None).await,
            expected,
            "{level:?}, mention: {mention}"
        );
    }

    s.set_level(s.ch_id, Some(NotifyLevel::All)).await;
    sqlx::query("UPDATE channel_members SET muted = TRUE WHERE channel_id = $1 AND user_id = $2")
        .bind(s.ch_id)
        .bind(s.target)
        .execute(&s.state.pool)
        .await
        .expect("mute");
    assert_eq!(
        s.post(s.ch_id, "anyone?", true, None).await,
        0,
        "mute overrides every level"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn every_message_on_all_reaches_the_phone_but_not_the_activity_panel(pool: PgPool) {
    let s = scene(pool).await;
    s.set_level(s.ch_id, Some(NotifyLevel::All)).await;

    assert_eq!(s.post(s.ch_id, "deploy finished", false, None).await, 1);
    assert!(
        s.activity().await.is_empty(),
        "Activity is for what is addressed to you"
    );
    assert_eq!(
        s.post(s.ch_id, "reply in a thread", false, Some(Uuid::new_v4()))
            .await,
        0,
        "a thread reply is not a new message in the channel"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_reply_also_sent_to_the_channel_reaches_everyone_on_all(pool: PgPool) {
    let s = scene(pool).await;
    s.set_level(s.ch_id, Some(NotifyLevel::All)).await;

    assert_eq!(
        s.reply_also_in_channel(Uuid::new_v4()).await,
        1,
        "a reply sent to the channel too is a message in the channel"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn the_workspace_default_applies_until_a_channel_sets_its_own(pool: PgPool) {
    let s = scene(pool).await;
    assert_eq!(
        s.post(s.ch_id, "hello", false, None).await,
        0,
        "mentions by default"
    );

    s.state
        .notification_repo
        .set_default(s.ws_id, s.target, NotifyLevel::All)
        .await
        .expect("set default");
    assert_eq!(s.post(s.ch_id, "hello", false, None).await, 1);

    s.set_level(s.ch_id, Some(NotifyLevel::Mentions)).await;
    assert_eq!(
        s.post(s.ch_id, "hello", false, None).await,
        0,
        "a level set on the channel wins"
    );

    s.set_level(s.ch_id, None).await;
    assert_eq!(
        s.post(s.ch_id, "hello", false, None).await,
        1,
        "back to the default"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_direct_message_reaches_the_phone_and_the_activity_panel(pool: PgPool) {
    let s = scene(pool).await;
    s.state
        .notification_repo
        .set_default(s.ws_id, s.target, NotifyLevel::Nothing)
        .await
        .expect("set default");
    let dm = s.direct_conversation().await;

    assert_eq!(
        s.post(dm, "lunch?", false, None).await,
        1,
        "a DM is addressed to you whatever the workspace default"
    );
    assert_eq!(s.activity().await, vec!["dm".to_string()]);

    s.set_level(dm, Some(NotifyLevel::Mentions)).await;
    assert_eq!(
        s.post(dm, "lunch??", false, None).await,
        0,
        "unless you said otherwise"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_direct_message_under_dnd_waits_in_activity(pool: PgPool) {
    let s = scene(pool).await;
    let dm = s.direct_conversation().await;
    s.state
        .notification_repo
        .set_dnd(
            s.ws_id,
            s.target,
            Some(chrono::Utc::now() + chrono::Duration::hours(1)),
        )
        .await
        .expect("set dnd");

    assert_eq!(s.post(dm, "lunch?", false, None).await, 0);
    assert_eq!(s.activity().await, vec!["dm".to_string()]);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_direct_message_that_reached_nobody_is_queued_for_email(pool: PgPool) {
    let s = scene(pool).await;
    s.state
        .push_repo
        .delete(s.target, &format!("{}/push/phone", s.service.address))
        .await
        .expect("unsubscribe");
    let dm = s.direct_conversation().await;

    s.post(dm, "call me", false, None).await;

    let direct: Vec<bool> =
        sqlx::query_scalar("SELECT direct FROM pending_mention_emails WHERE user_id = $1")
            .bind(s.target)
            .fetch_all(&s.state.pool)
            .await
            .expect("pending");
    assert_eq!(direct, vec![true]);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_mention_of_somebody_outside_the_channel_reaches_nobody(pool: PgPool) {
    let s = scene(pool).await;
    sqlx::query("DELETE FROM channel_members WHERE channel_id = $1 AND user_id = $2")
        .bind(s.ch_id)
        .bind(s.target)
        .execute(&s.state.pool)
        .await
        .expect("leave");

    assert_eq!(s.post(s.ch_id, "ping", true, None).await, 0);
    assert!(s.activity().await.is_empty());
}

#[test_macros::db_test(migrations = "../migrations")]
async fn the_digest_counts_mentions_and_direct_messages_apart(pool: PgPool) {
    let s = scene(pool).await;
    for direct in [false, false, true] {
        queue_due(&s.state, s.target, s.ws_id, direct).await;
    }

    assert_eq!(crate::notifications::email::flush_due(&s.state).await, 1);
    let (subject, body): (String, String) = sqlx::query_as(
        "SELECT subject, text_body FROM outbound_emails ORDER BY created_at DESC LIMIT 1",
    )
    .fetch_one(&s.state.pool)
    .await
    .expect("email");
    assert_eq!(
        subject,
        "You have 2 mentions and 1 direct message in Levels WS"
    );
    assert!(
        body.starts_with("You have 2 mentions and 1 direct message while you were away."),
        "{body}"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_digest_unsubscribes_in_one_click_and_a_visit_alone_changes_nothing(pool: PgPool) {
    let s = scene(pool).await;
    mention_emails_on(&s.state, s.ws_id, s.target).await;
    queue_due(&s.state, s.target, s.ws_id, false).await;
    assert_eq!(crate::notifications::email::flush_due(&s.state).await, 1);

    let (html, url): (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT html_body, list_unsubscribe FROM outbound_emails ORDER BY created_at DESC LIMIT 1",
    )
    .fetch_one(&s.state.pool)
    .await
    .expect("email");
    let url = url.expect("a List-Unsubscribe URL");
    let html = html.expect("an HTML part");
    assert!(html.contains(&url), "the footer links to it: {html}");
    assert!(html.contains("Levels WS"), "{html}");
    let path = url
        .strip_prefix("http://localhost")
        .expect("on the public URL")
        .to_string();

    let (status, _) = send(&s.app, "GET", &path, None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        sends_mention_emails(&s).await,
        "opening the link turns nothing off"
    );

    let (status, _) = send(&s.app, "POST", &path, None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        !sends_mention_emails(&s).await,
        "the one-click POST turns them off"
    );

    let (status, _) = send(
        &s.app,
        "POST",
        "/api/v1/email/unsubscribe/not-a-token",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

async fn sends_mention_emails(s: &Scene) -> bool {
    s.state
        .notification_repo
        .mention_emails(s.ws_id, s.target)
        .await
        .expect("the setting")
}

#[test_macros::db_test(migrations = "../migrations")]
async fn each_notification_carries_what_its_words_are_written_from(pool: PgPool) {
    let s = scene(pool).await;
    let author = s
        .state
        .profile_repo
        .name(s.ws_id, s.author)
        .await
        .expect("name")
        .expect("the author has a name");
    let dm = s.direct_conversation().await;
    s.post(s.ch_id, "look", true, None).await;
    s.post(dm, "lunch?", false, None).await;

    let rows: Vec<(String, Option<String>, serde_json::Value)> = sqlx::query_as(
        "SELECT notification_type::text, body, data FROM notifications \
          WHERE user_id = $1 ORDER BY created_at",
    )
    .bind(s.target)
    .fetch_all(&s.state.pool)
    .await
    .expect("notifications");
    let kinds: Vec<&str> = rows.iter().map(|(kind, _, _)| kind.as_str()).collect();
    assert_eq!(kinds, ["mention", "dm"]);

    let (_, body, mention) = &rows[0];
    assert_eq!(body.as_deref(), Some("look"));
    assert_eq!(mention["sender_name"], author.as_str());
    assert_eq!(mention["channel_name"], "levels");
    assert_eq!(mention["channel_id"], json!(s.ch_id));
    assert!(mention.get("keyword").is_none());

    let (_, body, direct) = &rows[1];
    assert_eq!(body.as_deref(), Some("lunch?"));
    assert_eq!(direct["sender_name"], author.as_str());
    assert_eq!(direct["channel_id"], json!(dm));
}

#[test_macros::db_test(migrations = "../migrations")]
async fn the_digest_is_written_in_the_language_the_reader_chose(pool: PgPool) {
    let s = scene(pool).await;
    sqlx::query(
        "UPDATE users SET preferences = preferences || '{\"language\": \"ja\"}' WHERE id = $1",
    )
    .bind(s.target)
    .execute(&s.state.pool)
    .await
    .expect("prefer Japanese");
    queue_due(&s.state, s.target, s.ws_id, false).await;

    assert_eq!(crate::notifications::email::flush_due(&s.state).await, 1);
    let (subject, html): (String, Option<String>) = sqlx::query_as(
        "SELECT subject, html_body FROM outbound_emails ORDER BY created_at DESC LIMIT 1",
    )
    .fetch_one(&s.state.pool)
    .await
    .expect("email");
    let japanese = crate::notifications::text::words(crate::profile::models::Language::Ja);
    let summary = japanese.get("email.mentioned", &[]);
    assert_eq!(
        subject,
        japanese.get(
            "email.inWorkspace",
            &[("summary", &summary), ("workspace", "Levels WS")]
        )
    );
    assert!(html.unwrap_or_default().contains(r#"<html lang="ja">"#));
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_keyword_matches_whole_words_whatever_the_case_or_accents(pool: PgPool) {
    let s = scene(pool).await;
    s.keywords(s.target, &["deploy", "c++", "a.b", "Čačak", "on call"])
        .await;

    let cases = [
        ("Deploy!", 1),
        ("deploý tonight", 1),
        ("we redeployed it", 0),
        ("deploy_script ran", 0),
        ("I love C++.", 1),
        ("cpp is not it", 0),
        ("a.b works", 1),
        ("axb does not", 0),
        ("vidimo se u cacak", 1),
        ("who is On Call?", 1),
    ];
    let mut expected = 0;
    for (content, hits) in cases {
        assert_eq!(
            s.post(s.ch_id, content, false, None).await,
            hits,
            "{content}"
        );
        expected += hits;
    }

    let activity = s.activity().await;
    assert_eq!(activity.len(), expected);
    assert!(activity.iter().all(|kind| kind == "keyword"));
    let data: serde_json::Value = sqlx::query_scalar(
        "SELECT data FROM notifications WHERE user_id = $1 ORDER BY created_at LIMIT 1",
    )
    .bind(s.target)
    .fetch_one(&s.state.pool)
    .await
    .expect("data");
    assert_eq!(data["keyword"], "deploy");
    assert_eq!(data["channel_name"], "levels");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_keyword_in_a_script_without_spaces_matches_inside_a_sentence(pool: PgPool) {
    let s = scene(pool).await;
    s.keywords(s.target, &["会議", "AWS請求", "ﾐｰﾃｨﾝｸﾞ"]).await;

    for (content, hits) in [
        ("明日の定例会議は10時から", 1),
        ("今月のAWS請求書を確認", 1),
        ("今月のxAWS請求書", 0),
        ("ミーティングは中止", 1),
        ("予定なし", 0),
    ] {
        assert_eq!(
            s.post(s.ch_id, content, false, None).await,
            hits,
            "{content}"
        );
    }
    let stored: Vec<String> = sqlx::query_scalar(
        "SELECT normalized FROM notification_keywords WHERE user_id = $1 ORDER BY position",
    )
    .bind(s.target)
    .fetch_all(&s.state.pool)
    .await
    .expect("keywords");
    assert_eq!(stored, ["会議", "aws請求", "ミーティング"]);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_mention_that_also_matches_a_keyword_is_one_mention(pool: PgPool) {
    let s = scene(pool).await;
    s.keywords(s.target, &["deploy"]).await;

    assert_eq!(s.post(s.ch_id, "can you deploy?", true, None).await, 1);
    assert_eq!(s.activity().await, vec!["mention"]);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_keyword_in_a_thread_notifies_even_somebody_who_does_not_follow_it(pool: PgPool) {
    let s = scene(pool).await;
    s.keywords(s.target, &["outage"]).await;

    assert_eq!(
        s.post(
            s.ch_id,
            "this looks like an outage",
            false,
            Some(Uuid::new_v4())
        )
        .await,
        1
    );
    assert_eq!(s.activity().await, vec!["keyword"]);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn muted_and_nothing_channels_never_notify_for_keywords(pool: PgPool) {
    let s = scene(pool).await;
    s.keywords(s.target, &["deploy"]).await;

    s.set_level(s.ch_id, Some(NotifyLevel::Nothing)).await;
    assert_eq!(s.post(s.ch_id, "deploy now", false, None).await, 0);

    s.set_level(s.ch_id, None).await;
    sqlx::query("UPDATE channel_members SET muted = TRUE WHERE channel_id = $1 AND user_id = $2")
        .bind(s.ch_id)
        .bind(s.target)
        .execute(&s.state.pool)
        .await
        .expect("mute");
    assert_eq!(s.post(s.ch_id, "deploy again", false, None).await, 0);
    assert!(s.activity().await.is_empty());
}

#[test_macros::db_test(migrations = "../migrations")]
async fn nobody_hears_their_own_keyword_or_one_in_a_channel_they_are_not_in(pool: PgPool) {
    let s = scene(pool).await;
    s.keywords(s.author, &["deploy"]).await;
    s.keywords(s.target, &["deploy"]).await;
    let private = seed_channel(&s.state, s.ws_id, s.author, "ops-private", true).await;

    assert_eq!(
        s.post(private, "deploy in the private room", false, None)
            .await,
        0
    );
    assert!(
        s.activity().await.is_empty(),
        "the target is not in that channel"
    );

    s.post(s.ch_id, "deploy here", false, None).await;
    let authors: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM notifications WHERE user_id = $1")
        .bind(s.author)
        .fetch_one(&s.state.pool)
        .await
        .expect("count");
    assert_eq!(authors, 0, "the author wrote the word");
    assert_eq!(s.activity().await, vec!["keyword"]);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_keyword_under_dnd_waits_in_activity(pool: PgPool) {
    let s = scene(pool).await;
    s.keywords(s.target, &["deploy"]).await;
    sqlx::query(
        "UPDATE workspace_members SET dnd_until = NOW() + INTERVAL '1 hour' \
          WHERE workspace_id = $1 AND user_id = $2",
    )
    .bind(s.ws_id)
    .bind(s.target)
    .execute(&s.state.pool)
    .await
    .expect("dnd");

    assert_eq!(s.post(s.ch_id, "deploy done", false, None).await, 0);
    assert_eq!(s.activity().await, vec!["keyword"]);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn the_digest_waits_while_the_schedule_pauses_notifications(pool: PgPool) {
    let s = scene(pool).await;
    queue_due(&s.state, s.target, s.ws_id, false).await;
    let now = chrono::Utc::now();
    let minute = |offset: i64| (((now.timestamp() / 60 + offset) % 1440 + 1440) % 1440) as i16;
    s.state
        .notification_repo
        .set_schedule(
            s.ws_id,
            s.target,
            true,
            &[1, 2, 3, 4, 5, 6, 7],
            minute(120),
            minute(180),
        )
        .await
        .expect("schedule");

    assert_eq!(crate::notifications::email::flush_due(&s.state).await, 0);

    s.state
        .notification_repo
        .set_schedule(
            s.ws_id,
            s.target,
            false,
            &[1, 2, 3, 4, 5, 6, 7],
            minute(120),
            minute(180),
        )
        .await
        .expect("schedule off");
    assert_eq!(crate::notifications::email::flush_due(&s.state).await, 1);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_pause_in_another_workspace_leaves_this_one_notifying(pool: PgPool) {
    let s = scene(pool).await;
    let elsewhere = seed_workspace(&s.state, s.target, "Elsewhere").await;
    s.state
        .notification_repo
        .set_dnd(
            elsewhere,
            s.target,
            Some(chrono::Utc::now() + chrono::Duration::hours(1)),
        )
        .await
        .expect("set dnd");

    assert_eq!(
        s.post(s.ch_id, "anyone?", true, None).await,
        1,
        "paused there, not here"
    );

    s.state
        .notification_repo
        .set_dnd(
            s.ws_id,
            s.target,
            Some(chrono::Utc::now() + chrono::Duration::hours(1)),
        )
        .await
        .expect("set dnd");
    assert_eq!(s.post(s.ch_id, "anyone?", true, None).await, 0);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn the_digest_waits_only_for_the_workspace_that_is_paused(pool: PgPool) {
    let s = scene(pool).await;
    let elsewhere = seed_workspace(&s.state, s.target, "Elsewhere").await;
    for ws in [s.ws_id, elsewhere] {
        queue_due(&s.state, s.target, ws, false).await;
    }
    s.state
        .notification_repo
        .set_dnd(
            elsewhere,
            s.target,
            Some(chrono::Utc::now() + chrono::Duration::hours(1)),
        )
        .await
        .expect("set dnd");

    assert_eq!(crate::notifications::email::flush_due(&s.state).await, 1);
    let waiting: Vec<Uuid> =
        sqlx::query_scalar("SELECT workspace_id FROM pending_mention_emails WHERE user_id = $1")
            .bind(s.target)
            .fetch_all(&s.state.pool)
            .await
            .expect("pending");
    assert_eq!(waiting, vec![elsewhere]);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_hook_message_notifies_its_creator_under_the_bot_name(pool: PgPool) {
    let s = scene(pool).await;
    let before = s.service.hits.load(Ordering::SeqCst);
    let mut conn = s.state.redis.clone();
    notify_message(
        &s.state,
        &s.state.notification_repo,
        &sender_for(&s.state),
        &mut conn,
        Uuid::new_v4(),
        &json!({
            "user_id": s.target.to_string(),
            "workspace_id": s.ws_id.to_string(),
            "channel_id": s.ch_id.to_string(),
            "id": seed_message(&s.state, s.ch_id, s.target, "build failed, @target").await,
            "content": "build failed, @target",
            "mentioned_user_ids": [s.target.to_string()],
            "metadata": { "bot": { "hook_id": Uuid::new_v4(), "name": "Deploybot" } },
        }),
    )
    .await;

    assert_eq!(
        s.service.hits.load(Ordering::SeqCst) - before,
        1,
        "the hook posts under its creator's id, and still reaches them"
    );
    assert_eq!(s.activity().await, vec!["mention"]);
    let sender: String =
        sqlx::query_scalar("SELECT sender_name FROM pending_mention_emails WHERE user_id = $1")
            .bind(s.target)
            .fetch_one(&s.state.pool)
            .await
            .expect("pending");
    assert_eq!(sender, "Deploybot", "named after the bot, not the creator");
}

#[sqlx::test(migrations = "../migrations")]
async fn a_mention_in_a_reply_sent_to_the_channel_is_read_with_the_channel(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (author, _, author_token) = seed_and_login(&app, &state, "mail-author", false).await;
    let (target, _, target_token) = seed_and_login(&app, &state, "mail-target", false).await;
    let ws_id = seed_workspace(&state, author, "Mail WS").await;
    add_ws_member(&state, ws_id, target, "member").await;
    let ch_id = seed_channel(&state, ws_id, author, "quiet", false).await;
    join_channel(&state, ch_id, target).await;
    mention_emails_on(&state, ws_id, target).await;

    let (_, root) = send(
        &app,
        "POST",
        &format!("/api/v1/channels/{ch_id}/messages"),
        Some(&author_token),
        Some(json!({ "content": "root" })),
    )
    .await;
    let (status, reply) = send(
        &app,
        "POST",
        &format!("/api/v1/channels/{ch_id}/messages"),
        Some(&author_token),
        Some(json!({ "content": "look @target", "thread_parent_id": root["id"], "also_to_channel": true })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{reply:?}");

    let mut conn = state.redis.clone();
    notify_message(
        &state,
        &state.notification_repo,
        &sender_for(&state),
        &mut conn,
        Uuid::new_v4(),
        &json!({
            "user_id": author.to_string(),
            "workspace_id": ws_id.to_string(),
            "channel_id": ch_id.to_string(),
            "id": reply["id"],
            "thread_parent_id": root["id"],
            "metadata": { "also_in_channel": true },
            "content": "look @target",
            "mentioned_user_ids": [target.to_string()],
        }),
    )
    .await;
    assert_eq!(pending_for(&state, target).await, 1);

    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/channels/{ch_id}/read"),
        Some(&target_token),
        Some(json!({ "message_id": reply["id"] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let unread: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM notifications WHERE user_id = $1 AND NOT is_read")
            .bind(target)
            .fetch_one(&state.pool)
            .await
            .expect("count");
    assert_eq!(unread, 0, "reading the channel reads the reply sent to it");

    sqlx::query("UPDATE pending_mention_emails SET created_at = NOW() - INTERVAL '10 minutes'")
        .execute(&state.pool)
        .await
        .expect("age the queue");
    assert_eq!(crate::notifications::email::flush_due(&state).await, 0);
    assert_eq!(pending_for(&state, target).await, 0, "and no email follows");
}

#[sqlx::test(migrations = "../migrations")]
async fn a_keyword_inside_a_forwarded_quote_alerts_nobody(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (author, _, _) = seed_and_login(&app, &state, "kw-author", false).await;
    let (target, _, target_token) = seed_and_login(&app, &state, "kw-target", false).await;
    let ws_id = seed_workspace(&state, author, "Keyword WS").await;
    add_ws_member(&state, ws_id, target, "member").await;
    let ch_id = seed_channel(&state, ws_id, author, "ops", false).await;
    join_channel(&state, ch_id, target).await;
    let (status, _) = send(
        &app,
        "PUT",
        &format!("/api/v1/workspaces/{ws_id}/notification-keywords"),
        Some(&target_token),
        Some(json!({ "keywords": ["deploy"] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let keyword_alerts = || async {
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM notifications WHERE user_id = $1 AND notification_type = 'keyword'",
        )
        .bind(target)
        .fetch_one(&state.pool)
        .await
        .expect("count")
    };
    let mut conn = state.redis.clone();
    let quoting = seed_message(&state, ch_id, author, "quoting").await;
    let adding = seed_message(&state, ch_id, author, "adding").await;
    let event = |id: Uuid, content: &str, forwarded: bool| {
        let mut event = json!({
            "user_id": author.to_string(),
            "workspace_id": ws_id.to_string(),
            "channel_id": ch_id.to_string(),
            "id": id,
            "content": content,
        });
        if forwarded {
            event["metadata"] = json!({ "forwarded_from": { "message_id": Uuid::new_v4() } });
        }
        event
    };

    notify_message(
        &state,
        &state.notification_repo,
        &sender_for(&state),
        &mut conn,
        Uuid::new_v4(),
        &event(quoting, "> the deploy is done\n\nfyi", true),
    )
    .await;
    assert_eq!(
        keyword_alerts().await,
        0,
        "the quote is somebody else's words"
    );

    notify_message(
        &state,
        &state.notification_repo,
        &sender_for(&state),
        &mut conn,
        Uuid::new_v4(),
        &event(adding, "fyi, deploy at noon\n\n> earlier words", true),
    )
    .await;
    assert_eq!(
        keyword_alerts().await,
        1,
        "what the forwarder wrote still counts"
    );
}

struct FakeRelay {
    address: String,
    seen: Arc<std::sync::Mutex<Vec<(axum::http::HeaderMap, serde_json::Value)>>>,
}

async fn fake_relay(status: StatusCode) -> FakeRelay {
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let record = seen.clone();
    let app = axum::Router::new().route(
        shared_common::push_relay::PUSH_PATH,
        axum::routing::post(
            move |headers: axum::http::HeaderMap,
                  axum::Json(body): axum::Json<serde_json::Value>| {
                let record = record.clone();
                async move {
                    record.lock().unwrap().push((headers, body));
                    status
                }
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a port for the fake relay");
    let address = format!("http://{}", listener.local_addr().expect("local addr"));
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    FakeRelay { address, seen }
}

fn relayed_sender(state: &AppState, relay: &FakeRelay) -> PushSender {
    PushSender::new(
        state.push_repo.clone(),
        VapidKeys {
            public_key: String::new(),
            private_key: String::new(),
            subject: "mailto:ops@test.local".into(),
        },
        crate::push::relay::RelayTarget {
            url: relay.address.clone(),
            key: "server-1.signature".into(),
        },
    )
}

struct Phone {
    keys: ece::EcKeyComponents,
    auth: [u8; 16],
    p256dh: String,
    auth_b64: String,
}

fn phone_keys() -> Phone {
    use base64::Engine;
    let (pair, auth) = ece::generate_keypair_and_auth_secret().expect("a phone key");
    let keys = pair.raw_components().expect("key components");
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    Phone {
        p256dh: b64.encode(keys.public_key()),
        auth_b64: b64.encode(auth),
        keys,
        auth,
    }
}

async fn register_phone(
    state: &AppState,
    user_id: Uuid,
    platform: &str,
    token: &str,
    voip_token: Option<&str>,
    phone: &Phone,
) {
    state
        .push_repo
        .upsert_device(
            user_id,
            &crate::push::repo::NewDevice {
                platform,
                token,
                voip_token,
                key_id: "phone-key-1",
                p256dh: &phone.p256dh,
                auth: &phone.auth_b64,
            },
        )
        .await
        .expect("register a phone");
}

fn opened(phone: &Phone, sealed: &str) -> serde_json::Value {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(sealed)
        .expect("base64url payload");
    let plain = ece::decrypt(&phone.keys, &phone.auth, &bytes).expect("the phone opens it");
    serde_json::from_slice(&plain).expect("json inside")
}

fn mention() -> crate::push::sender::PushPayload {
    crate::push::sender::PushPayload {
        title: "Ana in #general".into(),
        body: "the launch codes are 0000".into(),
        workspace_id: Some("w1".into()),
        channel_id: Some("c1".into()),
        message_id: Some("m1".into()),
        thread_parent_id: None,
        badge_count: 4,
    }
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_phone_registers_once_and_leaves_when_it_signs_out(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (user_id, _, token) = seed_and_login(&app, &state, "phone", false).await;
    let device = json!({
        "platform": "android",
        "token": "fcm:token-1",
        "key_id": "phone-key-1",
        "keys": { "p256dh": UA_PUBLIC, "auth": UA_AUTH },
    });

    for _ in 0..2 {
        let (status, body) = send(
            &app,
            "POST",
            "/api/v1/push/devices",
            Some(&token),
            Some(device.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["relay"], false, "no relay is configured here");
    }
    let devices = state
        .push_repo
        .list_devices_for_user(user_id)
        .await
        .unwrap();
    assert_eq!(devices.len(), 1, "registering again updates the one row");

    let mut broken = device.clone();
    broken["keys"]["p256dh"] = json!("not-a-key");
    let (status, _) = send(
        &app,
        "POST",
        "/api/v1/push/devices",
        Some(&token),
        Some(broken),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    let mut sneaky = device.clone();
    sneaky["token"] = json!("../../3/device/other");
    let (status, _) = send(
        &app,
        "POST",
        "/api/v1/push/devices",
        Some(&token),
        Some(sneaky),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    let (status, _) = send(
        &app,
        "DELETE",
        "/api/v1/push/devices",
        Some(&token),
        Some(json!({ "token": "fcm:token-1" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(state
        .push_repo
        .list_devices_for_user(user_id)
        .await
        .unwrap()
        .is_empty());
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_mention_reaches_the_phone_sealed_so_the_relay_reads_nothing(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (target, _, _) = seed_and_login(&app, &state, "phone-target", false).await;
    let phone = phone_keys();
    register_phone(&state, target, "android", "fcm-token-1", None, &phone).await;
    let relay = fake_relay(StatusCode::OK).await;

    relayed_sender(&state, &relay)
        .send_to_user(target, &mention())
        .await;

    let seen = relay.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    let (headers, body) = &seen[0];
    assert_eq!(headers["authorization"], "Bearer server-1.signature");
    assert_eq!(body["platform"], "fcm");
    assert_eq!(body["token"], "fcm-token-1");
    assert_eq!(body["kind"], "message");
    assert_eq!(body["key_id"], "phone-key-1");
    assert!(
        !body.to_string().contains("launch codes") && !body.to_string().contains("Ana"),
        "the relay sees no message text: {body}"
    );

    let inside = opened(&phone, body["payload"].as_str().unwrap());
    assert_eq!(inside["title"], "Ana in #general");
    assert_eq!(inside["body"], "the launch codes are 0000");
    assert_eq!(inside["path"], "/app/w1/c1/m1");
    assert_eq!(inside["badge"], 4);

    let devices = state.push_repo.list_devices_for_user(target).await.unwrap();
    assert!(devices[0].last_used_at.is_some());
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_phone_the_relay_calls_gone_is_forgotten(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (target, _, _) = seed_and_login(&app, &state, "phone-gone", false).await;
    register_phone(&state, target, "ios", "apns-token-1", None, &phone_keys()).await;
    let relay = fake_relay(StatusCode::GONE).await;

    relayed_sender(&state, &relay)
        .send_to_user(target, &mention())
        .await;

    assert_eq!(relay.seen.lock().unwrap().len(), 1);
    assert!(state
        .push_repo
        .list_devices_for_user(target)
        .await
        .unwrap()
        .is_empty());
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_server_with_no_relay_sends_phones_nothing(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (target, _, _) = seed_and_login(&app, &state, "phone-norelay", false).await;
    register_phone(
        &state,
        target,
        "android",
        "fcm-token-1",
        None,
        &phone_keys(),
    )
    .await;

    state.push_sender.send_to_user(target, &mention()).await;

    let devices = state.push_repo.list_devices_for_user(target).await.unwrap();
    assert_eq!(devices.len(), 1);
    assert!(devices[0].last_used_at.is_none(), "nothing was sent");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn an_iphone_rings_through_its_voip_token(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (target, _, _) = seed_and_login(&app, &state, "phone-ring", false).await;
    let (other, _, _) = seed_and_login(&app, &state, "phone-ring-old", false).await;
    let phone = phone_keys();
    register_phone(
        &state,
        target,
        "ios",
        "apns-alert",
        Some("apns-voip"),
        &phone,
    )
    .await;
    register_phone(&state, other, "ios", "apns-no-voip", None, &phone_keys()).await;
    let relay = fake_relay(StatusCode::OK).await;
    let sender = relayed_sender(&state, &relay);
    let huddle = Uuid::new_v4();
    let workspace = Uuid::new_v4();

    let ring = |caller: &str| {
        crate::push::relay::PhonePush::ring(
            caller.into(),
            "Incoming huddle".into(),
            workspace,
            huddle,
            Some(other),
        )
    };
    sender.ring_user(target, &ring("Ana")).await;
    sender.ring_user(other, &ring("Ben")).await;

    let seen = relay.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1, "a phone with no VoIP token cannot ring");
    let body = &seen[0].1;
    assert_eq!(body["platform"], "apns");
    assert_eq!(body["token"], "apns-voip");
    assert_eq!(body["kind"], "ring");
    let inside = opened(&phone, body["payload"].as_str().unwrap());
    assert_eq!(inside["title"], "Ana");
    assert_eq!(inside["huddle"]["huddle_id"], json!(huddle));
    assert_eq!(inside["huddle"]["workspace_id"], json!(workspace));
    assert_eq!(inside["path"], format!("/app/{workspace}"));
}

#[test_macros::db_test(migrations = "../migrations")]
async fn signing_out_everywhere_forgets_the_phones(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (target, _, _) = seed_and_login(&app, &state, "phone-revoked", false).await;
    register_phone(
        &state,
        target,
        "android",
        "fcm-token-1",
        None,
        &phone_keys(),
    )
    .await;

    crate::sessions::revoke(&state, target, crate::sessions::SessionScope::All, "test")
        .await
        .unwrap();

    assert!(state
        .push_repo
        .list_devices_for_user(target)
        .await
        .unwrap()
        .is_empty());
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_retry_reaches_only_the_people_the_first_try_missed(pool: PgPool) {
    use crate::notifications::consumer::handle;

    let s = scene(pool).await;
    let (missed, _) = seed(&s.state, "level-missed", false).await;
    add_ws_member(&s.state, s.ws_id, missed, "member").await;
    join_channel(&s.state, s.ch_id, missed).await;
    subscribe(
        &s.state,
        missed,
        &format!("{}/push/other", s.service.address),
    )
    .await;
    let event = shared_events::Event::new(
        "message.created",
        json!({
            "user_id": s.author,
            "workspace_id": s.ws_id,
            "channel_id": s.ch_id,
            "id": seed_message(&s.state, s.ch_id, s.author, "deploy").await,
            "content": "deploy",
            "mentioned_user_ids": [s.target, missed],
        }),
    );
    let push = sender_for(&s.state);
    let mut conn = s.state.redis.clone();
    let repo = &s.state.notification_repo;
    let run = |sql: String| {
        let pool = s.state.pool.clone();
        async move {
            sqlx::query(sqlx::AssertSqlSafe(sql))
                .execute(&pool)
                .await
                .expect("alter the table");
        }
    };

    run(format!(
        "ALTER TABLE notifications ADD CONSTRAINT one_fails CHECK (user_id <> '{missed}')"
    ))
    .await;
    assert!(
        !handle(&s.state, repo, &push, &mut conn, &event).await,
        "one person was not notified, so the event is tried again"
    );
    assert_eq!(s.service.hits.load(Ordering::SeqCst), 1);

    run("ALTER TABLE notifications DROP CONSTRAINT one_fails".into()).await;
    assert!(handle(&s.state, repo, &push, &mut conn, &event).await);
    assert_eq!(
        s.service.hits.load(Ordering::SeqCst),
        2,
        "the retry pushes to the person who was missed, not to both"
    );
    assert_eq!(s.activity().await, ["mention"]);

    assert!(handle(&s.state, repo, &push, &mut conn, &event).await);
    assert_eq!(
        s.service.hits.load(Ordering::SeqCst),
        2,
        "a redelivery of a finished event notifies nobody"
    );
}
