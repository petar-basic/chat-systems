use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

use shared_events::Event;

use super::common::*;
use crate::state::AppState;
use crate::workflows::{listener, runner};

pub(super) fn post_to(channel: Uuid, text: &str) -> Value {
    json!({ "type": "send_message", "channel_id": channel, "text": text })
}

fn dm_to(user: Uuid, text: &str) -> Value {
    json!({ "type": "send_dm", "to": { "kind": "person", "user_id": user }, "text": text })
}

fn scheduled(name: &str, steps: Vec<Value>) -> Value {
    json!({
        "name": name,
        "definition": {
            "trigger": { "type": "schedule", "days": ["mon", "tue", "wed", "thu", "fri"], "time": "09:50", "timezone": "Europe/Belgrade" },
            "steps": steps,
        },
    })
}

pub(super) fn webhook(name: &str, variables: &[&str], steps: Vec<Value>) -> Value {
    json!({
        "name": name,
        "definition": { "trigger": { "type": "webhook", "variables": variables }, "steps": steps },
    })
}

pub(super) fn dm_back(text: &str) -> Value {
    json!({ "type": "send_dm", "to": { "kind": "trigger_user" }, "text": text })
}

pub(super) fn on_reaction(name: &str, channel: Uuid, emoji: &str, steps: Vec<Value>) -> Value {
    json!({
        "name": name,
        "definition": {
            "trigger": { "type": "reaction_added", "channel_id": channel, "emoji": emoji },
            "steps": steps,
        },
    })
}

pub(super) fn on_join(name: &str, channel: Uuid, steps: Vec<Value>) -> Value {
    json!({
        "name": name,
        "definition": { "trigger": { "type": "member_joined", "channel_id": channel }, "steps": steps },
    })
}

pub(super) async fn deliver(state: &AppState) {
    let rows = sqlx::query_as::<_, (Uuid, String, Value, chrono::DateTime<chrono::Utc>)>(
        "SELECT event_id, event_type, payload, created_at FROM event_outbox
          WHERE event_type IN ('reaction.added', 'channel.member_joined') ORDER BY id",
    )
    .fetch_all(&state.pool)
    .await
    .unwrap();
    for (id, event_type, payload, timestamp) in rows {
        let event = Event {
            id,
            event_type,
            payload,
            timestamp,
            stream_id: None,
            stream_workspace_id: None,
        };
        listener::handle(state, &event).await.unwrap();
        listener::handle(state, &event).await.unwrap();
    }
}

pub(super) async fn dms(state: &AppState, ws: Uuid, from: Uuid, to: Uuid) -> Vec<String> {
    let Some(conversation) = state
        .conversation_repo
        .find_direct(ws, from, to)
        .await
        .unwrap()
    else {
        return Vec::new();
    };
    bot_messages(state, conversation.id)
        .await
        .into_iter()
        .map(|(content, _)| content)
        .collect()
}

pub(super) async fn create(
    app: &axum::Router,
    token: &str,
    ws: Uuid,
    body: Value,
) -> (StatusCode, Value) {
    send(
        app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/workflows"),
        Some(token),
        Some(body),
    )
    .await
}

pub(super) async fn built(app: &axum::Router, token: &str, ws: Uuid, body: Value) -> Value {
    let (status, workflow) = create(app, token, ws, body).await;
    assert_eq!(status, StatusCode::OK, "{workflow:?}");
    workflow
}

async fn act(
    app: &axum::Router,
    token: &str,
    workflow: &Value,
    action: &str,
) -> (StatusCode, Value) {
    send(
        app,
        "POST",
        &format!(
            "/api/v1/workflows/{}/{action}",
            workflow["id"].as_str().unwrap()
        ),
        Some(token),
        None,
    )
    .await
}

async fn list(app: &axum::Router, token: &str, ws: Uuid) -> Vec<String> {
    let (status, body) = send(
        app,
        "GET",
        &format!("/api/v1/workspaces/{ws}/workflows"),
        Some(token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["name"].as_str().unwrap().to_string())
        .collect()
}

pub(super) fn hook_path(workflow: &Value) -> String {
    let url = workflow["webhook_url"].as_str().expect("a webhook url");
    url[url.find("/api/v1/").unwrap()..].to_string()
}

pub(super) async fn call(
    app: &axum::Router,
    path: &str,
    key: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method("POST")
        .uri(path)
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(key) = key {
        builder = builder.header("idempotency-key", key);
    }
    let request = builder
        .body(Body::from(serde_json::to_vec(&body).unwrap()))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

pub(super) async fn runs(app: &axum::Router, token: &str, workflow: &Value) -> Vec<Value> {
    let (status, body) = send(
        app,
        "GET",
        &format!(
            "/api/v1/workflows/{}/runs",
            workflow["id"].as_str().unwrap()
        ),
        Some(token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    body["data"].as_array().unwrap().clone()
}

pub(super) async fn bot_messages(state: &AppState, channel: Uuid) -> Vec<(String, Value)> {
    sqlx::query_as::<_, (String, Value)>(
        "SELECT content, metadata FROM messages WHERE channel_id = $1 AND metadata ? 'bot' ORDER BY created_at",
    )
    .bind(channel)
    .fetch_all(&state.pool)
    .await
    .unwrap()
}

pub(super) async fn workspace_with_member(
    app: &axum::Router,
    state: &AppState,
    prefix: &str,
) -> (Uuid, Uuid, String, Uuid, String) {
    let (owner_id, _, owner) = seed_and_login(app, state, &format!("{prefix}-owner"), false).await;
    let ws = seed_workspace(state, owner_id, "Workflow WS").await;
    let (member_id, _, member) =
        seed_and_login(app, state, &format!("{prefix}-member"), false).await;
    add_ws_member(state, ws, member_id, "member").await;
    (ws, owner_id, owner, member_id, member)
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_member_builds_edits_disables_and_deletes_a_workflow(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (ws, owner_id, owner, member_id, member) =
        workspace_with_member(&app, &state, "wf-life").await;
    let general = seed_channel(&state, ws, owner_id, "standup", false).await;

    let workflow = built(
        &app,
        &member,
        ws,
        scheduled("Standup", vec![post_to(general, "standup in 10")]),
    )
    .await;
    assert_eq!(workflow["enabled"], true, "a new workflow runs at once");
    assert_eq!(workflow["created_by"], json!(member_id));
    assert_eq!(workflow["version"], 1);
    assert!(workflow["webhook_url"].is_null());
    assert_eq!(
        workflow["definition"]["trigger"]["days"]
            .as_array()
            .unwrap()
            .len(),
        5
    );
    let next: chrono::DateTime<chrono::Utc> =
        serde_json::from_value(workflow["next_run_at"].clone()).expect("a next run");
    assert!(next > chrono::Utc::now());

    let (status, edited) = send(
        &app,
        "PUT",
        &format!("/api/v1/workflows/{}", workflow["id"].as_str().unwrap()),
        Some(&member),
        Some(scheduled(
            " Standup reminder ",
            vec![post_to(general, "standup in 5")],
        )),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{edited:?}");
    assert_eq!(edited["name"], "Standup reminder");
    assert_eq!(edited["version"], 2);
    assert_eq!(edited["enabled"], true, "editing keeps it running");
    assert!(!edited["next_run_at"].is_null());

    let (third_id, _, third) = seed_and_login(&app, &state, "wf-life-third", false).await;
    add_ws_member(&state, ws, third_id, "member").await;
    assert_eq!(list(&app, &member, ws).await, vec!["Standup reminder"]);
    assert!(
        list(&app, &third, ws).await.is_empty(),
        "a member sees only their own"
    );
    assert_eq!(
        list(&app, &owner, ws).await,
        vec!["Standup reminder"],
        "an admin sees every one"
    );
    let (status, _) = send(
        &app,
        "GET",
        &format!("/api/v1/workflows/{}", workflow["id"].as_str().unwrap()),
        Some(&third),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, disabled) = act(&app, &member, &workflow, "disable").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(disabled["enabled"], false);
    assert!(disabled["next_run_at"].is_null());
    let (status, enabled) = act(&app, &member, &workflow, "enable").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(enabled["enabled"], true);
    assert!(
        !enabled["next_run_at"].is_null(),
        "turning it on schedules it again"
    );

    let (status, _) = send(
        &app,
        "DELETE",
        &format!("/api/v1/workflows/{}", workflow["id"].as_str().unwrap()),
        Some(&member),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(list(&app, &member, ws).await.is_empty());

    let actions: Vec<String> = sqlx::query_scalar(
        "SELECT action FROM audit_log WHERE workspace_id = $1 AND resource_type = 'workflow' ORDER BY created_at, id",
    )
    .bind(ws)
    .fetch_all(&state.pool)
    .await
    .unwrap();
    assert_eq!(
        actions,
        vec![
            "workflow.created",
            "workflow.updated",
            "workflow.disabled",
            "workflow.enabled",
            "workflow.deleted"
        ]
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_definition_the_creator_could_not_carry_out_is_refused_at_save(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (ws, owner_id, _, member_id, member) =
        workspace_with_member(&app, &state, "wf-refuse").await;
    let open = seed_channel(&state, ws, owner_id, "open", false).await;
    let secret = seed_channel(&state, ws, owner_id, "secret", true).await;
    let (outsider_id, _) = seed(&state, "wf-refuse-outsider", false).await;

    let mut bad_zone = scheduled("Bad zone", vec![post_to(open, "hi")]);
    bad_zone["definition"]["trigger"]["timezone"] = json!("Mars/Olympus");
    let cases = [
        (bad_zone, "\"Mars/Olympus\" isn't a timezone"),
        (
            scheduled("Secret", vec![post_to(secret, "hi")]),
            "Step 1: you can't post in that channel",
        ),
        (
            scheduled("Self", vec![post_to(open, "ok"), dm_to(member_id, "me")]),
            "Step 2: a workflow can't send you a DM; pick someone else",
        ),
        (
            scheduled("Outsider", vec![dm_to(outsider_id, "hi")]),
            "Step 1: you can't message that person",
        ),
        (
            scheduled("Vars", vec![post_to(open, "{{webhook.x}}")]),
            "Step 1: {{webhook.x}} isn't available for this trigger",
        ),
        (
            scheduled("  ", vec![post_to(open, "hi")]),
            "Give the workflow a name",
        ),
    ];
    for (body, expected) in cases {
        let (status, error) = create(&app, &member, ws, body).await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{expected}: {error:?}"
        );
        assert!(
            error["error"]
                .as_str()
                .unwrap_or_default()
                .contains(expected),
            "{expected}: {error:?}"
        );
    }
    assert!(list(&app, &member, ws).await.is_empty());
}

#[test_macros::db_test(migrations = "../migrations")]
async fn admins_can_keep_building_to_themselves(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (ws, owner_id, owner, _, member) = workspace_with_member(&app, &state, "wf-builders").await;
    let open = seed_channel(&state, ws, owner_id, "open", false).await;
    let (guest_id, _, guest) = seed_and_login(&app, &state, "wf-builders-guest", false).await;
    add_ws_member(&state, ws, guest_id, "guest").await;

    let (status, _) = create(
        &app,
        &guest,
        ws,
        scheduled("Guest", vec![post_to(open, "hi")]),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "guests never build");

    let mine = built(
        &app,
        &member,
        ws,
        scheduled("Mine", vec![post_to(open, "hi")]),
    )
    .await;

    let (status, settings) = send(
        &app,
        "PATCH",
        &format!("/api/v1/workspaces/{ws}"),
        Some(&owner),
        Some(json!({ "workflow_builders": "admins" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(settings["settings"]["workflow_builders"], "admins");

    let (status, error) = create(
        &app,
        &member,
        ws,
        scheduled("Later", vec![post_to(open, "hi")]),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(error
        .to_string()
        .contains("Only admins can build workflows"));
    let (status, _) = act(&app, &member, &mine, "enable").await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "nor turn on what they built before"
    );

    built(
        &app,
        &owner,
        ws,
        scheduled("Admin's", vec![post_to(open, "hi")]),
    )
    .await;

    let (status, _) = send(
        &app,
        "PUT",
        &format!("/api/v1/workflows/{}", mine["id"].as_str().unwrap()),
        Some(&owner),
        Some(scheduled("Taken over", vec![post_to(open, "hi")])),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "an admin doesn't rewrite someone else's"
    );
    let (status, _) = act(&app, &owner, &mine, "disable").await;
    assert_eq!(status, StatusCode::OK, "but can turn it off");
    let (status, _) = send(
        &app,
        "DELETE",
        &format!("/api/v1/workflows/{}", mine["id"].as_str().unwrap()),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "and delete it");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_webhook_call_runs_once_per_request_and_posts_as_the_workflow(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (ws, owner_id, _, member_id, member) = workspace_with_member(&app, &state, "wf-hook").await;
    let incidents = seed_channel(&state, ws, owner_id, "incidents", false).await;
    let (bob_id, _) = seed(&state, "wf-hook-bob", false).await;
    add_ws_member(&state, ws, bob_id, "member").await;
    let (carol_id, _) = seed(&state, "wf-hook-carol", false).await;
    add_ws_member(&state, ws, carol_id, "member").await;
    for user in [member_id, bob_id, carol_id] {
        state
            .workspace_service
            .repo()
            .add_channel_member(
                incidents,
                user,
                &crate::workspace::models::ChannelRole::Member,
            )
            .await
            .unwrap();
    }

    let workflow = built(
        &app,
        &member,
        ws,
        webhook(
            "Page",
            &["service", "code"],
            vec![post_to(
                incidents,
                &format!(
                    "{{{{webhook.service}}}} returned {{{{ webhook.code }}}}, @[Bob]({bob_id})"
                ),
            )],
        ),
    )
    .await;
    let path = hook_path(&workflow);

    let (status, _) = call(
        &app,
        "/api/v1/workflows/webhook/not-a-token",
        None,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    act(&app, &member, &workflow, "disable").await;
    let (status, _) = call(&app, &path, None, json!({})).await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "a turned-off workflow doesn't take calls"
    );

    let (status, _) = act(&app, &member, &workflow, "enable").await;
    assert_eq!(status, StatusCode::OK);
    let body =
        json!({ "service": format!("api @[Carol]({carol_id})"), "code": 503, "extra": "ignored" });
    let (status, first) = call(&app, &path, Some("req-1"), body.clone()).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{first:?}");
    let (_, again) = call(&app, &path, Some("req-1"), body.clone()).await;
    assert_eq!(
        again["run_id"], first["run_id"],
        "a redelivered request is the same run"
    );

    assert_eq!(runner::run_pending(&state).await.unwrap(), 1);
    assert_eq!(runner::run_pending(&state).await.unwrap(), 0);

    let posted = bot_messages(&state, incidents).await;
    assert_eq!(posted.len(), 1, "one run, one message");
    let (content, metadata) = &posted[0];
    assert_eq!(
        content,
        &format!("api @[Carol]({carol_id}) returned 503, @[Bob]({bob_id})")
    );
    assert_eq!(metadata["bot"]["workflow_id"], workflow["id"]);
    assert_eq!(metadata["bot"]["name"], "Page");

    let mentions: Vec<(Uuid, i32)> = sqlx::query_as(
        "SELECT user_id, mention_count FROM channel_members WHERE channel_id = $1 AND user_id = ANY($2) ORDER BY user_id = $3 DESC",
    )
    .bind(incidents)
    .bind(vec![bob_id, carol_id])
    .bind(bob_id)
    .fetch_all(&state.pool)
    .await
    .unwrap();
    assert_eq!(
        mentions,
        vec![(bob_id, 1), (carol_id, 0)],
        "the builder's mention counts; one smuggled in through a variable doesn't"
    );

    let history = runs(&app, &member, &workflow).await;
    assert_eq!(history.len(), 1);
    assert_eq!(history[0]["status"], "succeeded");
    assert_eq!(history[0]["steps"][0]["succeeded"], true);
    assert!(history[0]["steps"][0]["message_id"].is_string());

    let (status, second) = call(&app, &path, None, body).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_ne!(
        second["run_id"], first["run_id"],
        "without a key every call is its own run"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_busy_webhook_is_rate_limited(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (ws, owner_id, owner, _, _) = workspace_with_member(&app, &state, "wf-busy").await;
    let open = seed_channel(&state, ws, owner_id, "open", false).await;
    let workflow = built(
        &app,
        &owner,
        ws,
        webhook("Busy", &[], vec![post_to(open, "ping")]),
    )
    .await;
    let path = hook_path(&workflow);

    for _ in 0..crate::workflows::routes::RUNS_PER_MINUTE {
        let (status, _) = call(&app, &path, None, json!({})).await;
        assert_eq!(status, StatusCode::ACCEPTED);
    }
    let (status, _) = call(&app, &path, None, json!({})).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_schedule_queues_one_run_per_instant_and_skips_one_it_missed(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (ws, owner_id, owner, _, _) = workspace_with_member(&app, &state, "wf-sched").await;
    let open = seed_channel(&state, ws, owner_id, "open", false).await;
    let workflow = built(
        &app,
        &owner,
        ws,
        scheduled("Standup", vec![post_to(open, "standup in 10")]),
    )
    .await;
    let id = Uuid::parse_str(workflow["id"].as_str().unwrap()).unwrap();

    let set_next = |minutes_ago: i64| {
        sqlx::query("UPDATE workflows SET next_run_at = NOW() - make_interval(mins => $2::int) WHERE id = $1")
            .bind(id)
            .bind(minutes_ago as i32)
            .execute(&state.pool)
    };
    let next_run = || async {
        sqlx::query_scalar::<_, chrono::DateTime<chrono::Utc>>(
            "SELECT next_run_at FROM workflows WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&state.pool)
        .await
        .unwrap()
    };

    set_next(1).await.unwrap();
    let due: chrono::DateTime<chrono::Utc> = next_run().await;
    assert_eq!(runner::queue_due_schedules(&state).await.unwrap(), 1);
    assert!(
        next_run().await > chrono::Utc::now(),
        "it moves on to the next instant"
    );
    assert_eq!(runner::queue_due_schedules(&state).await.unwrap(), 0);

    sqlx::query("UPDATE workflows SET next_run_at = $2 WHERE id = $1")
        .bind(id)
        .bind(due)
        .execute(&state.pool)
        .await
        .unwrap();
    assert_eq!(runner::queue_due_schedules(&state).await.unwrap(), 1);
    let queued: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM workflow_runs WHERE workflow_id = $1")
            .bind(id)
            .fetch_one(&state.pool)
            .await
            .unwrap();
    assert_eq!(queued, 1, "the same instant delivered twice is one run");

    runner::run_pending(&state).await.unwrap();
    assert_eq!(bot_messages(&state, open).await.len(), 1);

    set_next(120).await.unwrap();
    assert_eq!(
        runner::queue_due_schedules(&state).await.unwrap(),
        0,
        "a standup reminder two hours late is worse than none"
    );
    assert!(next_run().await > chrono::Utc::now());
}

#[test_macros::db_test(migrations = "../migrations")]
async fn each_step_runs_with_what_its_creator_can_do_at_that_moment(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (ws, owner_id, _, member_id, member) =
        workspace_with_member(&app, &state, "wf-authority").await;
    let open = seed_channel(&state, ws, owner_id, "open", false).await;
    let secret = seed_channel(&state, ws, owner_id, "secret", true).await;
    state
        .workspace_service
        .repo()
        .add_channel_member(
            secret,
            member_id,
            &crate::workspace::models::ChannelRole::Member,
        )
        .await
        .unwrap();

    let workflow = built(
        &app,
        &member,
        ws,
        webhook(
            "Two places",
            &[],
            vec![post_to(open, "first"), post_to(secret, "second")],
        ),
    )
    .await;
    state
        .workspace_service
        .repo()
        .remove_channel_member(secret, member_id)
        .await
        .unwrap();

    call(&app, &hook_path(&workflow), None, json!({})).await;
    runner::run_pending(&state).await.unwrap();

    assert_eq!(
        bot_messages(&state, open).await.len(),
        1,
        "the step it could still do ran"
    );
    assert!(bot_messages(&state, secret).await.is_empty());
    let history = runs(&app, &member, &workflow).await;
    assert_eq!(history[0]["status"], "failed");
    assert_eq!(
        history[0]["error"],
        "Step 2 (Send a message): Its creator can no longer post in that channel"
    );
    let steps = history[0]["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[0]["succeeded"], true);
    assert_eq!(steps[1]["succeeded"], false);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_dm_step_messages_the_person_in_one_conversation(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (ws, _, _, member_id, member) = workspace_with_member(&app, &state, "wf-dm").await;
    let (bob_id, _) = seed(&state, "wf-dm-bob", false).await;
    add_ws_member(&state, ws, bob_id, "member").await;

    let workflow = built(
        &app,
        &member,
        ws,
        webhook(
            "Welcome",
            &["topic"],
            vec![dm_to(bob_id, "Read up on {{webhook.topic}}")],
        ),
    )
    .await;
    let path = hook_path(&workflow);
    call(&app, &path, None, json!({ "topic": "onboarding" })).await;
    call(&app, &path, None, json!({ "topic": "the runbook" })).await;
    runner::run_pending(&state).await.unwrap();

    let conversation = state
        .conversation_repo
        .find_direct(ws, member_id, bob_id)
        .await
        .unwrap()
        .expect("a DM between the builder and the recipient");
    let contents: Vec<String> = bot_messages(&state, conversation.id)
        .await
        .into_iter()
        .map(|(content, _)| content)
        .collect();
    assert_eq!(
        contents,
        vec!["Read up on onboarding", "Read up on the runbook"]
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_creator_leaving_turns_their_workflows_off_and_tells_the_admins(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (ws, owner_id, owner, member_id, member) =
        workspace_with_member(&app, &state, "wf-leave").await;
    let open = seed_channel(&state, ws, owner_id, "open", false).await;
    let workflow = built(
        &app,
        &member,
        ws,
        webhook("Pager", &[], vec![post_to(open, "ping")]),
    )
    .await;
    let id = Uuid::parse_str(workflow["id"].as_str().unwrap()).unwrap();

    let (status, _) = send(
        &app,
        "DELETE",
        &format!("/api/v1/workspaces/{ws}/members/{member_id}"),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let enabled: bool = sqlx::query_scalar("SELECT enabled FROM workflows WHERE id = $1")
        .bind(id)
        .fetch_one(&state.pool)
        .await
        .unwrap();
    assert!(!enabled);
    let told: Vec<(Option<String>, Value)> = sqlx::query_as(
        "SELECT body, data FROM notifications WHERE user_id = $1 AND data ->> 'workflow_id' = $2",
    )
    .bind(owner_id)
    .bind(id.to_string())
    .fetch_all(&state.pool)
    .await
    .unwrap();
    assert_eq!(told.len(), 1);
    let (body, data) = &told[0];
    assert_eq!(*body, None);
    assert_eq!(data["notice"], "workflow_stopped");
    assert_eq!(data["workflow_name"], "Pager");
    assert_eq!(data["stopped"], "left_workspace");
    let (status, _) = call(&app, &hook_path(&workflow), None, json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT);

    add_ws_member(&state, ws, member_id, "member").await;
    let (status, _) = act(&app, &member, &workflow, "enable").await;
    assert_eq!(status, StatusCode::OK);
    call(&app, &hook_path(&workflow), None, json!({})).await;
    sqlx::query("DELETE FROM workspace_members WHERE workspace_id = $1 AND user_id = $2")
        .bind(ws)
        .bind(member_id)
        .execute(&state.pool)
        .await
        .unwrap();
    runner::run_pending(&state).await.unwrap();
    assert!(
        bot_messages(&state, open).await.is_empty(),
        "nothing posts on a departed member's behalf"
    );
    let (status, history) = send(
        &app,
        "GET",
        &format!("/api/v1/workflows/{id}/runs"),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        history["data"][0]["error"],
        "The person who built it is no longer in this workspace"
    );
    let enabled: bool = sqlx::query_scalar("SELECT enabled FROM workflows WHERE id = $1")
        .bind(id)
        .fetch_one(&state.pool)
        .await
        .unwrap();
    assert!(!enabled, "the run that noticed turns it off too");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_suspended_creators_workflow_stops_and_an_admin_can_take_it_over(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (ws, owner_id, owner, member_id, member) =
        workspace_with_member(&app, &state, "wf-suspend").await;
    let (_, _, instance_admin) = seed_and_login(&app, &state, "wf-instance-admin", true).await;
    let open = seed_channel(&state, ws, owner_id, "open", false).await;
    let workflow = built(
        &app,
        &member,
        ws,
        webhook("Pager", &[], vec![post_to(open, "ping")]),
    )
    .await;
    let id = Uuid::parse_str(workflow["id"].as_str().unwrap()).unwrap();
    assert_eq!(workflow["creator_gone"], false);

    let (status, _) = act(&app, &owner, &workflow, "owner").await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "a workflow whose creator is still here is theirs"
    );

    sqlx::query("UPDATE users SET status = 'suspended' WHERE id = $1")
        .bind(member_id)
        .execute(&state.pool)
        .await
        .unwrap();
    let (status, _) = call(&app, &hook_path(&workflow), None, json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    runner::run_pending(&state).await.unwrap();
    assert!(
        bot_messages(&state, open).await.is_empty(),
        "nothing posts on a suspended member's behalf"
    );
    let history = runs(&app, &owner, &workflow).await;
    assert_eq!(history[0]["error"], "The person who built it is suspended");
    let enabled: bool = sqlx::query_scalar("SELECT enabled FROM workflows WHERE id = $1")
        .bind(id)
        .fetch_one(&state.pool)
        .await
        .unwrap();
    assert!(!enabled, "the run that noticed turns it off");

    sqlx::query("UPDATE users SET status = 'active' WHERE id = $1")
        .bind(member_id)
        .execute(&state.pool)
        .await
        .unwrap();
    let (status, _) = act(&app, &member, &workflow, "enable").await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/admin/users/{member_id}/suspend"),
        Some(&instance_admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let told: Vec<(Option<String>, Value)> = sqlx::query_as(
        "SELECT body, data FROM notifications WHERE user_id = $1 AND data ->> 'workflow_id' = $2 ORDER BY created_at",
    )
    .bind(owner_id)
    .bind(id.to_string())
    .fetch_all(&state.pool)
    .await
    .unwrap();
    let (body, data) = told.last().expect("the owner is told");
    assert_eq!(*body, None);
    assert_eq!(data["workflow_name"], "Pager");
    assert_eq!(data["stopped"], "inactive");
    let audited: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_log WHERE action = 'workflow.disabled' AND resource_id = $1",
    )
    .bind(id)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert_eq!(audited, 1, "suspending turns it off on the record");

    let (status, _) = act(&app, &member, &workflow, "owner").await;
    assert_ne!(status, StatusCode::OK, "a member cannot take it over");
    let (status, taken) = act(&app, &owner, &workflow, "owner").await;
    assert_eq!(status, StatusCode::OK, "{taken:?}");
    assert_eq!(taken["created_by"], owner_id.to_string());
    assert_eq!(taken["creator_gone"], false);
    assert_eq!(taken["enabled"], false, "the new owner turns it on");
    let audited: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_log WHERE action = 'workflow.taken_over' AND resource_id = $1 AND user_id = $2",
    )
    .bind(id)
    .bind(owner_id)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert_eq!(audited, 1);
    let (status, _) = act(&app, &owner, &taken, "enable").await;
    assert_eq!(status, StatusCode::OK);

    assert_ne!(hook_path(&taken), hook_path(&workflow));
    let (status, _) = call(&app, &hook_path(&workflow), None, json!({})).await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "the link the old owner knew is retired with the take-over"
    );
    let (status, _) = call(&app, &hook_path(&taken), None, json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED);

    let (status, rotated) = act(&app, &owner, &taken, "rotate").await;
    assert_eq!(status, StatusCode::OK, "{rotated:?}");
    assert_ne!(hook_path(&rotated), hook_path(&taken));
    let (status, _) = call(&app, &hook_path(&taken), None, json!({})).await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "rotating retires the link"
    );
    let (status, _) = act(&app, &member, &rotated, "rotate").await;
    assert_ne!(
        status,
        StatusCode::OK,
        "only its owner or an admin rotates it"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn the_unused_hook_types_are_gone(pool: PgPool) {
    let (_, state) = app_and_state(pool).await;
    let types: Vec<String> = sqlx::query_scalar("SELECT unnest(enum_range(NULL::hook_type))::text")
        .fetch_all(&state.pool)
        .await
        .unwrap();
    assert_eq!(
        types,
        vec!["incoming_webhook", "outgoing_webhook", "slash_command"]
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_reaction_in_its_channel_starts_one_run_even_when_delivered_twice(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (ws, owner_id, owner, member_id, member) =
        workspace_with_member(&app, &state, "wf-react").await;
    let incidents = seed_channel(&state, ws, owner_id, "incidents", false).await;
    let elsewhere = seed_channel(&state, ws, owner_id, "elsewhere", false).await;
    let alerts = seed_channel(&state, ws, owner_id, "alerts", false).await;
    let (bob_id, _, bob) = seed_and_login(&app, &state, "wf-react-bob", false).await;
    add_ws_member(&state, ws, bob_id, "member").await;

    let workflow = built(
        &app,
        &member,
        ws,
        on_reaction(
            "Incident",
            incidents,
            "\u{1F6A8}",
            vec![
                post_to(
                    alerts,
                    "{{trigger.user}} flagged {{trigger.message_link}} in {{trigger.channel}}: {{trigger.message}}",
                ),
                dm_back("Thanks for flagging it"),
            ],
        ),
    )
    .await;
    assert_eq!(workflow["definition"]["trigger"]["type"], "reaction_added");

    let mut posted = Vec::new();
    for channel in [incidents, elsewhere] {
        let (status, message) = send(
            &app,
            "POST",
            &format!("/api/v1/channels/{channel}/messages"),
            Some(&owner),
            Some(json!({ "content": format!("db is slow, @[Test User]({member_id})") })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{message:?}");
        posted.push(message["id"].as_str().unwrap().to_string());
    }
    for (message, emoji) in [
        (&posted[0], "\u{1F6A8}"),
        (&posted[0], "\u{1F44D}"),
        (&posted[1], "\u{1F6A8}"),
    ] {
        let (status, body) = send(
            &app,
            "POST",
            &format!("/api/v1/messages/{message}/reactions"),
            Some(&bob),
            Some(json!({ "emoji": emoji })),
        )
        .await;
        assert!(status.is_success(), "{status}: {body:?}");
    }

    deliver(&state).await;
    runner::run_pending(&state).await.unwrap();

    let history = runs(&app, &member, &workflow).await;
    assert_eq!(history.len(), 1, "one run for the one matching reaction");
    assert_eq!(history[0]["status"], "succeeded", "{:?}", history[0]);
    let alerted = bot_messages(&state, alerts).await;
    assert_eq!(alerted.len(), 1);
    assert_eq!(
        alerted[0].0,
        format!(
            "@[Test User]({bob_id}) flagged {}/app/{ws}/{incidents}/{} in #incidents: db is slow, @[Test User]({member_id})",
            state.config.public_url, posted[0]
        )
    );
    let mentioned: Value = sqlx::query_scalar(
        "SELECT payload->'mentioned_user_ids' FROM event_outbox
          WHERE event_type = 'message.created' AND payload->>'channel_id' = $1",
    )
    .bind(alerts.to_string())
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert_eq!(
        mentioned,
        json!([bob_id]),
        "the person who reacted is mentioned; a mention inside their message notifies nobody"
    );
    assert_eq!(
        dms(&state, ws, member_id, bob_id).await,
        vec!["Thanks for flagging it"]
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn joining_a_channel_starts_its_member_joined_workflows_whichever_way_it_happens(
    pool: PgPool,
) {
    let (app, state) = app_and_state(pool).await;
    let (ws, owner_id, owner, member_id, member) =
        workspace_with_member(&app, &state, "wf-join").await;
    let lobby = seed_channel(&state, ws, owner_id, "lobby", false).await;
    let general: Uuid =
        sqlx::query_scalar("SELECT id FROM channels WHERE workspace_id = $1 AND is_default")
            .bind(ws)
            .fetch_one(&state.pool)
            .await
            .unwrap();

    let welcome = built(
        &app,
        &member,
        ws,
        on_join(
            "Welcome",
            lobby,
            vec![dm_back("Welcome {{trigger.user}} to {{trigger.channel}}")],
        ),
    )
    .await;
    let newcomer = built(
        &app,
        &member,
        ws,
        on_join("Newcomer", general, vec![dm_back("Glad you're here")]),
    )
    .await;

    let (carol_id, _, carol) = seed_and_login(&app, &state, "wf-join-carol", false).await;
    add_ws_member(&state, ws, carol_id, "member").await;
    let (dave_id, _) = seed(&state, "wf-join-dave", false).await;
    add_ws_member(&state, ws, dave_id, "member").await;
    let (erin_id, _) = seed(&state, "wf-join-erin", false).await;
    add_ws_member(&state, ws, erin_id, "member").await;
    let (frank_id, _, frank) = seed_and_login(&app, &state, "wf-join-frank", false).await;

    for _ in 0..2 {
        let (status, _) = send(
            &app,
            "POST",
            &format!("/api/v1/channels/{lobby}/join"),
            Some(&carol),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }
    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/channels/{lobby}/members"),
        Some(&owner),
        Some(json!({ "user_id": dave_id })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = send(
        &app,
        "POST",
        &format!("/api/v1/channels/{lobby}/commands"),
        Some(&owner),
        Some(json!({ "command": "invite", "text": format!("@[Erin]({erin_id})") })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/channels/{lobby}/join"),
        Some(&member),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, invite) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/invites"),
        Some(&owner),
        Some(json!({ "max_uses": 1 })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{invite:?}");
    let (status, _) = send(
        &app,
        "POST",
        &format!(
            "/api/v1/invites/{}/accept",
            invite["token"].as_str().unwrap()
        ),
        Some(&frank),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    deliver(&state).await;
    runner::run_pending(&state).await.unwrap();

    for person in [carol_id, dave_id, erin_id] {
        assert_eq!(
            dms(&state, ws, member_id, person).await,
            vec![format!("Welcome @[Test User]({person}) to #lobby")],
            "one welcome, however they joined"
        );
    }
    let history = runs(&app, &member, &welcome).await;
    assert_eq!(history.len(), 4, "carol once, dave, erin and the builder");
    assert!(history.iter().all(|run| run["status"] == "succeeded"));
    let own = history
        .iter()
        .flat_map(|run| run["steps"].as_array().unwrap())
        .filter(|step| step["message_id"].is_null())
        .count();
    assert_eq!(own, 1, "the builder joining sends them nothing");

    assert_eq!(
        dms(&state, ws, member_id, frank_id).await,
        vec!["Glad you're here"]
    );
    assert_eq!(runs(&app, &member, &newcomer).await.len(), 1);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_private_channel_trigger_needs_its_creator_in_the_channel(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (ws, owner_id, owner, member_id, member) =
        workspace_with_member(&app, &state, "wf-private").await;
    let secret = seed_channel(&state, ws, owner_id, "secret", true).await;
    let open = seed_channel(&state, ws, owner_id, "open", false).await;
    let body = on_join(
        "Secret welcome",
        secret,
        vec![post_to(open, "someone joined")],
    );

    let (status, error) = create(&app, &member, ws, body.clone()).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(error["error"], "You can't see the channel it listens to");

    state
        .workspace_service
        .repo()
        .add_channel_member(
            secret,
            member_id,
            &crate::workspace::models::ChannelRole::Member,
        )
        .await
        .unwrap();
    let workflow = built(&app, &member, ws, body).await;

    let (eve_id, _) = seed(&state, "wf-private-eve", false).await;
    add_ws_member(&state, ws, eve_id, "member").await;
    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/channels/{secret}/members"),
        Some(&owner),
        Some(json!({ "user_id": eve_id })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    state
        .workspace_service
        .repo()
        .remove_channel_member(secret, member_id)
        .await
        .unwrap();

    deliver(&state).await;
    runner::run_pending(&state).await.unwrap();

    assert!(bot_messages(&state, open).await.is_empty());
    let history = runs(&app, &member, &workflow).await;
    assert_eq!(history[0]["status"], "failed");
    assert_eq!(
        history[0]["error"],
        "Its creator can no longer see the channel it listens to"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_busy_event_trigger_is_rate_limited(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (ws, owner_id, _, _, member) = workspace_with_member(&app, &state, "wf-busy").await;
    let lobby = seed_channel(&state, ws, owner_id, "lobby", false).await;
    let workflow = built(
        &app,
        &member,
        ws,
        on_join("Busy", lobby, vec![post_to(lobby, "hi")]),
    )
    .await;

    let limit = crate::workflows::routes::RUNS_PER_MINUTE;
    for _ in 0..=limit {
        let event = Event::new(
            "channel.member_joined",
            json!({ "channel_id": lobby, "workspace_id": ws, "user_id": Uuid::new_v4() }),
        );
        listener::handle(&state, &event).await.unwrap();
    }

    let history = runs(&app, &member, &workflow).await;
    assert_eq!(history.len() as u64, limit + 1);
    let skipped: Vec<&Value> = history
        .iter()
        .filter(|run| run["status"] == "failed")
        .collect();
    assert_eq!(skipped.len(), 1);
    assert_eq!(
        skipped[0]["error"],
        format!("Skipped: it started more than {limit} times in a minute")
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_run_that_could_not_be_queued_is_queued_once_on_a_later_try(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (ws, owner_id, _, _, member) = workspace_with_member(&app, &state, "wf-retry").await;
    let lobby = seed_channel(&state, ws, owner_id, "lobby", false).await;
    let workflow = built(
        &app,
        &member,
        ws,
        on_join("Welcome", lobby, vec![post_to(lobby, "hi")]),
    )
    .await;
    let event = Event::new(
        "channel.member_joined",
        json!({ "channel_id": lobby, "workspace_id": ws, "user_id": Uuid::new_v4() }),
    );

    let failed = without_table(&state, "workflow_runs", listener::handle(&state, &event)).await;
    assert!(failed.is_err());

    listener::handle(&state, &event).await.unwrap();
    listener::handle(&state, &event).await.unwrap();
    assert_eq!(runs(&app, &member, &workflow).await.len(), 1);
}

pub(super) fn shortcut(name: &str, channel: Uuid, steps: Vec<Value>) -> Value {
    json!({
        "name": name,
        "definition": { "trigger": { "type": "shortcut", "channel_id": channel }, "steps": steps },
    })
}

fn time_off_form() -> Value {
    json!({
        "type": "form",
        "to": { "kind": "trigger_user" },
        "title": "Time off",
        "fields": [
            { "name": "reason", "label": "Reason", "kind": "long_text", "required": true },
            { "name": "kind", "label": "Kind", "kind": "select", "options": ["Sick", "Holiday"], "required": true },
            { "name": "cover", "label": "Cover", "kind": "person" },
            { "name": "from", "label": "From", "kind": "date" },
        ],
    })
}

pub(super) async fn start(
    app: &axum::Router,
    token: &str,
    workflow: &Value,
    key: Option<&str>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method("POST")
        .uri(format!(
            "/api/v1/workflows/{}/start",
            workflow["id"].as_str().unwrap()
        ))
        .header(header::AUTHORIZATION, format!("Bearer {token}"));
    if let Some(key) = key {
        builder = builder.header("idempotency-key", key);
    }
    let response = app
        .clone()
        .oneshot(builder.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn shortcut_names(
    app: &axum::Router,
    token: &str,
    channel: Uuid,
) -> (StatusCode, Vec<String>) {
    let (status, body) = send(
        app,
        "GET",
        &format!("/api/v1/channels/{channel}/workflow-shortcuts"),
        Some(token),
        None,
    )
    .await;
    let names = body["data"]
        .as_array()
        .map(|shortcuts| {
            shortcuts
                .iter()
                .map(|s| s["name"].as_str().unwrap().to_string())
                .collect()
        })
        .unwrap_or_default();
    (status, names)
}

pub(super) async fn join(state: &AppState, channel: Uuid, users: &[Uuid]) {
    for user in users {
        state
            .workspace_service
            .repo()
            .add_channel_member(
                channel,
                *user,
                &crate::workspace::models::ChannelRole::Member,
            )
            .await
            .unwrap();
    }
}

pub(super) async fn fill(
    app: &axum::Router,
    token: &str,
    form: &Value,
    answers: Value,
) -> (StatusCode, Value) {
    send(
        app,
        "POST",
        &format!(
            "/api/v1/workflow-runs/{}/forms/{}",
            form["run_id"].as_str().unwrap(),
            form["position"]
        ),
        Some(token),
        Some(json!({ "answers": answers })),
    )
    .await
}

async fn command(app: &axum::Router, token: &str, channel: Uuid, text: &str) -> String {
    let (status, body) = send(
        app,
        "POST",
        &format!("/api/v1/channels/{channel}/commands"),
        Some(token),
        Some(json!({ "command": "workflow", "text": text })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    body["text"].as_str().unwrap().to_string()
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_shortcut_runs_for_whoever_can_post_in_its_channel(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (ws, owner_id, owner, member_id, member) =
        workspace_with_member(&app, &state, "wf-short").await;
    let open = seed_channel(&state, ws, owner_id, "open", false).await;
    let secret = seed_channel(&state, ws, owner_id, "secret", true).await;
    join(&state, open, &[member_id]).await;

    let built_one = built(
        &app,
        &member,
        ws,
        shortcut(
            "Ask",
            open,
            vec![post_to(
                open,
                "{{trigger.user}} asked in {{trigger.channel}}",
            )],
        ),
    )
    .await;
    act(&app, &member, &built_one, "disable").await;
    assert_eq!(
        shortcut_names(&app, &owner, open).await,
        (StatusCode::OK, vec![])
    );
    let (status, _) = start(&app, &owner, &built_one, None).await;
    assert_eq!(status, StatusCode::CONFLICT);

    let workflow = act(&app, &member, &built_one, "enable").await.1;
    assert_eq!(
        shortcut_names(&app, &owner, open).await,
        (StatusCode::OK, vec!["Ask".to_string()])
    );
    let (status, _) = shortcut_names(&app, &member, secret).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, first) = start(&app, &owner, &workflow, Some("click-1")).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{first:?}");
    let (_, again) = start(&app, &owner, &workflow, Some("click-1")).await;
    assert_eq!(first["run_id"], again["run_id"]);
    assert_eq!(command(&app, &owner, open, "").await, "Shortcuts here: Ask");
    assert_eq!(
        command(&app, &owner, open, "ask").await,
        "Started \u{201c}Ask\u{201d}."
    );
    assert_eq!(
        command(&app, &owner, secret, "ask").await,
        "This channel has no workflow shortcuts."
    );
    runner::run_pending(&state).await.unwrap();
    let contents: Vec<String> = bot_messages(&state, open)
        .await
        .into_iter()
        .map(|(content, _)| content)
        .collect();
    let asked = format!("@[Test User]({owner_id}) asked in #open");
    assert_eq!(contents, vec![asked.clone(), asked]);

    let hook = built(
        &app,
        &member,
        ws,
        webhook("Hook", &[], vec![post_to(open, "x")]),
    )
    .await;
    let (status, _) = start(&app, &owner, &hook, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let private = built(
        &app,
        &owner,
        ws,
        shortcut("Hidden", secret, vec![post_to(secret, "x")]),
    )
    .await;
    let (status, _) = start(&app, &member, &private, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    act(&app, &member, &workflow, "disable").await;
    let (status, _) = start(&app, &owner, &workflow, None).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        shortcut_names(&app, &owner, open).await.1,
        Vec::<String>::new()
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_busy_shortcut_is_rate_limited(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (ws, owner_id, owner, _, _) = workspace_with_member(&app, &state, "wf-short-busy").await;
    let open = seed_channel(&state, ws, owner_id, "open", false).await;
    let workflow = built(
        &app,
        &owner,
        ws,
        shortcut("Busy", open, vec![post_to(open, "x")]),
    )
    .await;

    for _ in 0..crate::workflows::routes::RUNS_PER_MINUTE {
        let (status, _) = start(&app, &owner, &workflow, None).await;
        assert_eq!(status, StatusCode::ACCEPTED);
    }
    let (status, _) = start(&app, &owner, &workflow, None).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_form_waits_for_its_person_and_hands_their_answers_on(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (ws, owner_id, owner, member_id, member) =
        workspace_with_member(&app, &state, "wf-form").await;
    let (bob_id, bob_email) = seed(&state, "wf-form-bob", false).await;
    add_ws_member(&state, ws, bob_id, "member").await;
    let bob = login(&app, &bob_email, "password123").await;
    let requests = seed_channel(&state, ws, owner_id, "requests", false).await;
    join(&state, requests, &[member_id, bob_id]).await;

    let mut summary = post_to(requests, "{{trigger.user}} is off, {{form.cover}} covers");
    summary["summary"] = json!(true);
    let workflow = built(
        &app,
        &member,
        ws,
        shortcut("Time off", requests, vec![time_off_form(), summary]),
    )
    .await;
    start(&app, &bob, &workflow, None).await;
    runner::run_pending(&state).await.unwrap();
    assert_eq!(runs(&app, &member, &workflow).await[0]["status"], "waiting");
    runner::run_pending(&state).await.unwrap();

    let conversation = state
        .conversation_repo
        .find_direct(ws, member_id, bob_id)
        .await
        .unwrap()
        .expect("the form arrives in a DM from the builder");
    let sent = bot_messages(&state, conversation.id).await;
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, "Time off");
    let form = sent[0].1["form"].clone();
    assert_eq!(form["recipient_id"], json!(bob_id));
    assert_eq!(form["fields"].as_array().unwrap().len(), 4);
    assert!(form["submitted_at"].is_null());

    let (status, _) = fill(
        &app,
        &owner,
        &form,
        json!({ "reason": "x", "kind": "Sick" }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    for (answers, refusal) in [
        (
            json!({ "kind": "Sick" }),
            "\u{201c}Reason\u{201d} needs an answer",
        ),
        (
            json!({ "reason": "x", "kind": "Maybe" }),
            "\u{201c}Kind\u{201d} has no choice \u{201c}Maybe\u{201d}",
        ),
        (
            json!({ "reason": "x", "kind": "Sick", "cover": Uuid::new_v4() }),
            "\u{201c}Cover\u{201d} must be someone in this workspace",
        ),
        (
            json!({ "reason": "x", "kind": "Sick", "from": "next week" }),
            "\u{201c}From\u{201d} needs a date",
        ),
        (
            json!({ "reason": "x", "kind": "Sick", "mood": "ok" }),
            "\"mood\" is not a question in this form",
        ),
    ] {
        let (status, body) = fill(&app, &bob, &form, answers).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refusal}");
        assert_eq!(body["error"], refusal);
    }

    let answers =
        json!({ "reason": " Dentist ", "kind": "Sick", "cover": owner_id, "from": "2026-11-02" });
    let (status, body) = fill(&app, &bob, &form, answers.clone()).await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    let (status, _) = fill(&app, &bob, &form, answers).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let sent = bot_messages(&state, conversation.id).await;
    assert!(sent[0].1["form"]["submitted_at"].is_string());

    runner::run_pending(&state).await.unwrap();
    let posted = bot_messages(&state, requests).await;
    let cover = format!("@[Test User]({owner_id})");
    assert_eq!(
        posted.iter().map(|(content, _)| content.clone()).collect::<Vec<_>>(),
        vec![format!(
            "@[Test User]({bob_id}) is off, {cover} covers\n\n**Reason**  \nDentist\n\n**Kind**  \nSick\n\n**Cover**  \n{cover}\n\n**From**  \n2026-11-02"
        )]
    );
    assert_eq!(
        posted[0].1["fields"],
        json!([
            { "label": "Reason", "value": "Dentist" },
            { "label": "Kind", "value": "Sick" },
            { "label": "Cover", "value": cover },
            { "label": "From", "value": "2026-11-02" },
        ])
    );
    assert_eq!(posted[0].1["bot"]["workflow_id"], workflow["id"]);
    let history = runs(&app, &member, &workflow).await;
    assert_eq!(history[0]["status"], "succeeded");
    assert_eq!(history[0]["steps"].as_array().unwrap().len(), 2);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_form_for_its_builder_waits_in_the_channel_until_it_expires(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (ws, owner_id, _, member_id, member) =
        workspace_with_member(&app, &state, "wf-expire").await;
    let requests = seed_channel(&state, ws, owner_id, "requests", false).await;
    join(&state, requests, &[member_id]).await;
    let workflow = built(
        &app,
        &member,
        ws,
        shortcut(
            "Time off",
            requests,
            vec![time_off_form(), post_to(requests, "done")],
        ),
    )
    .await;
    start(&app, &member, &workflow, None).await;
    runner::run_pending(&state).await.unwrap();

    let sent = bot_messages(&state, requests).await;
    assert_eq!(sent.len(), 1);
    let form = sent[0].1["form"].clone();
    assert_eq!(form["recipient_id"], json!(member_id));

    assert_eq!(runner::expire_forms(&state).await.unwrap(), 0);
    sqlx::query("UPDATE workflow_forms SET expires_at = NOW() - INTERVAL '1 minute'")
        .execute(&state.pool)
        .await
        .unwrap();
    assert_eq!(runner::expire_forms(&state).await.unwrap(), 1);
    assert_eq!(runner::expire_forms(&state).await.unwrap(), 0);

    let history = runs(&app, &member, &workflow).await;
    assert_eq!(history[0]["status"], "expired");
    assert_eq!(
        history[0]["error"],
        "Nobody filled in the form within 7 days"
    );
    assert_eq!(
        bot_messages(&state, requests).await[0].1["form"]["expired"],
        true
    );
    let (status, body) = fill(
        &app,
        &member,
        &form,
        json!({ "reason": "x", "kind": "Sick" }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"], "This form has expired");
    runner::run_pending(&state).await.unwrap();
    assert_eq!(bot_messages(&state, requests).await.len(), 1);
}

pub(super) async fn requests_list(
    app: &axum::Router,
    token: &str,
    ws: Uuid,
    channel: Option<Uuid>,
) -> Value {
    let choices = |labels: &[&str]| json!({ "choices": labels.iter().map(|l| json!({ "label": l })).collect::<Vec<_>>() });
    let (status, list) = send(
        app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/lists"),
        Some(token),
        Some(json!({
            "title": "Time off",
            "channel_id": channel,
            "columns": [
                { "name": "Request", "kind": "text" },
                { "name": "Who", "kind": "person" },
                { "name": "Kind", "kind": "select", "options": choices(&["Sick", "Holiday"]) },
                { "name": "From", "kind": "date" },
                { "name": "Days", "kind": "number" },
                { "name": "Status", "kind": "select", "options": choices(&["Open", "Approved"]) },
            ],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list:?}");
    list
}

pub(super) fn column_id(list: &Value, name: &str) -> String {
    list["columns"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == name)
        .expect("a column")["id"]
        .as_str()
        .unwrap()
        .to_string()
}

pub(super) fn choice_id(list: &Value, column: &str, label: &str) -> Value {
    list["columns"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == column)
        .unwrap()["options"]["choices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["label"] == label)
        .expect("a choice")["id"]
        .clone()
}

pub(super) fn fill_cell(list: &Value, column: &str, value: &str) -> Value {
    json!({ "column_id": column_id(list, column), "value": value })
}

pub(super) fn add_to(list: &Value, cells: Vec<Value>) -> Value {
    json!({ "type": "add_list_item", "list_id": list["list"]["id"], "cells": cells })
}

async fn items_of(app: &axum::Router, token: &str, list: &Value) -> Vec<Value> {
    let (status, body) = send(
        app,
        "GET",
        &format!(
            "/api/v1/lists/{}/items",
            list["list"]["id"].as_str().unwrap()
        ),
        Some(token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    body["data"].as_array().cloned().unwrap_or_default()
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_form_answer_becomes_a_list_item_that_a_later_step_updates(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (ws, owner_id, _, member_id, member) = workspace_with_member(&app, &state, "wf-list").await;
    let (bob_id, bob_email) = seed(&state, "wf-list-bob", false).await;
    add_ws_member(&state, ws, bob_id, "member").await;
    let bob = login(&app, &bob_email, PASSWORD).await;
    let requests = seed_channel(&state, ws, owner_id, "requests", false).await;
    join(&state, requests, &[member_id, bob_id]).await;
    let list = requests_list(&app, &member, ws, Some(requests)).await;

    let form = json!({
        "type": "form",
        "to": { "kind": "trigger_user" },
        "title": "Time off",
        "fields": [
            { "name": "reason", "label": "Reason", "kind": "short_text", "required": true },
            { "name": "kind", "label": "Kind", "kind": "select", "options": ["Sick", "Holiday"] },
            { "name": "from", "label": "From", "kind": "date" },
            { "name": "days", "label": "Days", "kind": "short_text" },
        ],
    });
    let add = add_to(
        &list,
        vec![
            fill_cell(&list, "Request", "{{form.reason}}"),
            fill_cell(&list, "Who", "{{trigger.user}}"),
            fill_cell(&list, "Kind", "{{form.kind}}"),
            fill_cell(&list, "From", "{{form.from}}"),
            fill_cell(&list, "Days", "{{form.days}}"),
            fill_cell(&list, "Status", "Open"),
        ],
    );
    let update = json!({ "type": "update_list_item", "from_step": 1, "cells": [fill_cell(&list, "Status", "approved")] });
    let workflow = built(
        &app,
        &member,
        ws,
        shortcut("Time off", requests, vec![form, add, update]),
    )
    .await;

    start(&app, &bob, &workflow, None).await;
    runner::run_pending(&state).await.unwrap();
    let conversation = state
        .conversation_repo
        .find_direct(ws, member_id, bob_id)
        .await
        .unwrap()
        .expect("the form arrives in a DM");
    let card = bot_messages(&state, conversation.id).await[0].1["form"].clone();
    let (status, body) = fill(
        &app,
        &bob,
        &card,
        json!({ "reason": "Dentist", "kind": "Sick", "from": "2026-11-02", "days": "2" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    runner::run_pending(&state).await.unwrap();

    let history = runs(&app, &member, &workflow).await;
    assert_eq!(history[0]["status"], "succeeded", "{history:?}");
    let items = items_of(&app, &member, &list).await;
    assert_eq!(items.len(), 1);
    let item = &items[0];
    let values = &item["values"];
    assert_eq!(values[column_id(&list, "Request")], "Dentist");
    assert_eq!(values[column_id(&list, "Who")], json!(bob_id));
    assert_eq!(
        values[column_id(&list, "Kind")],
        choice_id(&list, "Kind", "Sick")
    );
    assert_eq!(values[column_id(&list, "From")], "2026-11-02");
    assert_eq!(values[column_id(&list, "Days")], json!(2.0));
    assert_eq!(
        values[column_id(&list, "Status")],
        choice_id(&list, "Status", "Approved")
    );
    assert_eq!(item["created_by"], json!(member_id));
    let steps = history[0]["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 3);
    assert_eq!(steps[1]["list_item_id"], item["id"]);
    assert_eq!(steps[2]["list_item_id"], item["id"]);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_list_step_is_checked_against_its_columns_when_saved(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (ws, owner_id, owner, member_id, member) =
        workspace_with_member(&app, &state, "wf-list-check").await;
    let requests = seed_channel(&state, ws, owner_id, "requests", false).await;
    join(&state, requests, &[member_id]).await;
    let list = requests_list(&app, &member, ws, Some(requests)).await;
    let private = requests_list(&app, &owner, ws, None).await;
    let form = |options: &[&str]| {
        json!({
            "type": "form",
            "to": { "kind": "trigger_user" },
            "title": "Ask",
            "fields": [
                { "name": "kind", "label": "Kind", "kind": "select", "options": options },
                { "name": "from", "label": "From", "kind": "date" },
            ],
        })
    };
    let cases = [
        (
            vec![add_to(&private, vec![fill_cell(&private, "Request", "x")])],
            "Step 1: you can't add to that list",
        ),
        (
            vec![add_to(&list, vec![json!({ "column_id": Uuid::new_v4(), "value": "x" })])],
            "Step 1: that list has no such column",
        ),
        (
            vec![add_to(&list, vec![fill_cell(&list, "Status", "Maybe")])],
            "Step 1: \u{201c}Status\u{201d} has no choice \u{201c}Maybe\u{201d}",
        ),
        (
            vec![add_to(&list, vec![fill_cell(&list, "Days", "{{trigger.user}}")])],
            "Step 1: \u{201c}Days\u{201d} can't take {{trigger.user}}",
        ),
        (
            vec![add_to(&list, vec![fill_cell(&list, "Who", &Uuid::new_v4().to_string())])],
            "Step 1: \u{201c}Who\u{201d} must be someone in this workspace",
        ),
        (
            vec![
                form(&["Sick", "Holiday"]),
                add_to(&list, vec![fill_cell(&list, "Who", "{{form.from}}")]),
            ],
            "Step 2: \u{201c}Who\u{201d} can't take {{form.from}}",
        ),
        (
            vec![
                form(&["Sick", "Remote"]),
                add_to(&list, vec![fill_cell(&list, "Kind", "{{form.kind}}")]),
            ],
            "Step 2: \u{201c}Kind\u{201d} has no choice \u{201c}Remote\u{201d}, which {{form.kind}} can answer",
        ),
        (
            vec![
                add_to(&list, vec![fill_cell(&list, "Request", "x")]),
                json!({ "type": "update_list_item", "from_step": 0, "cells": [fill_cell(&list, "Request", "y")] }),
            ],
            "Step 2: \u{201c}Request\u{201d} isn't a person, choice or checkbox column",
        ),
    ];
    for (steps, expected) in cases {
        let (status, body) = create(&app, &member, ws, shortcut("Check", requests, steps)).await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{expected}: {body:?}"
        );
        assert_eq!(body["error"], expected);
    }
    let (status, body) = create(
        &app,
        &member,
        ws,
        shortcut(
            "Fine",
            requests,
            vec![add_to(
                &list,
                vec![fill_cell(&list, "Who", &owner_id.to_string())],
            )],
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_value_its_column_cannot_hold_fails_the_step(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (ws, owner_id, _, member_id, member) =
        workspace_with_member(&app, &state, "wf-list-run").await;
    let requests = seed_channel(&state, ws, owner_id, "requests", false).await;
    join(&state, requests, &[member_id]).await;
    let list = requests_list(&app, &member, ws, Some(requests)).await;
    let workflow = built(
        &app,
        &member,
        ws,
        webhook(
            "Count",
            &["days"],
            vec![add_to(
                &list,
                vec![fill_cell(&list, "Days", "{{webhook.days}}")],
            )],
        ),
    )
    .await;
    let path = hook_path(&workflow);
    call(&app, &path, Some("a"), json!({ "days": "lots" })).await;
    runner::run_pending(&state).await.unwrap();
    call(&app, &path, Some("b"), json!({ "days": 3 })).await;
    runner::run_pending(&state).await.unwrap();

    let history = runs(&app, &member, &workflow).await;
    let mut outcomes: Vec<(String, Value)> = history
        .iter()
        .map(|run| {
            (
                run["status"].as_str().unwrap().to_string(),
                run["error"].clone(),
            )
        })
        .collect();
    outcomes.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        outcomes,
        vec![
            (
                "failed".to_string(),
                json!("Step 1 (Add a list item): \u{201c}Days\u{201d} needs a number, not \u{201c}lots\u{201d}")
            ),
            ("succeeded".to_string(), Value::Null),
        ]
    );
    let items = items_of(&app, &member, &list).await;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["values"][column_id(&list, "Days")], json!(3.0));
}
