use axum::http::StatusCode;
use serde_json::json;
use sqlx::PgPool;

use super::common::*;

fn incoming_hook(channel: uuid::Uuid, name: &str) -> serde_json::Value {
    json!({ "hook_type": "incoming_webhook", "name": name, "config": { "channel_id": channel } })
}

#[test_macros::db_test(migrations = "../migrations")]
async fn owner_can_create_hook(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Hooks WS").await;
    let ch = seed_channel(&state, ws, owner_id, "deploys", false).await;

    let (status, body) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/hooks"),
        Some(&token),
        Some(json!({
            "hook_type": "incoming_webhook",
            "name": "deploy-bot",
            "description": "Posts deploy events",
            "config": { "channel_id": ch }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "owner creates hook: {body:?}");
    assert!(body["id"].is_string(), "hook id returned: {body:?}");
    assert!(
        body["config"]["token"].is_string(),
        "server mints a token for incoming webhooks: {body:?}"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn incoming_webhook_requires_channel_id(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Hooks WS").await;

    let (status, _body) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/hooks"),
        Some(&token),
        Some(json!({
            "hook_type": "incoming_webhook",
            "name": "no-channel",
            "config": { "url": "https://example.test/in" }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn incoming_webhook_posts_message_to_channel(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Hooks WS").await;
    let ch = seed_channel(&state, ws, owner_id, "deploys", false).await;

    let (status, body) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/hooks"),
        Some(&token),
        Some(json!({
            "hook_type": "incoming_webhook",
            "name": "deploy-bot",
            "config": { "channel_id": ch }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    let webhook_token = body["config"]["token"].as_str().expect("token").to_string();

    // No auth header — the URL token is the only credential.
    let (post_status, post_body) = send(
        &app,
        "POST",
        &format!("/api/v1/hooks/incoming/{webhook_token}"),
        None,
        Some(json!({ "text": "deploy succeeded :rocket:" })),
    )
    .await;
    assert_eq!(post_status, StatusCode::OK, "incoming post: {post_body:?}");

    let (list_status, list_body) = send(
        &app,
        "GET",
        &format!("/api/v1/channels/{ch}/messages"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(list_status, StatusCode::OK, "{list_body:?}");
    let found = list_body["data"]
        .as_array()
        .expect("data array")
        .iter()
        .any(|m| m["content"].as_str() == Some("deploy succeeded :rocket:"));
    assert!(
        found,
        "webhook message must land in the channel: {list_body:?}"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn incoming_webhook_invalid_token_rejected(pool: PgPool) {
    let (app, _state) = app_and_state(pool).await;
    let (status, _body) = send(
        &app,
        "POST",
        "/api/v1/hooks/incoming/not-a-real-token",
        None,
        Some(json!({ "text": "hello" })),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn ws_admin_can_create_hook(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _) = seed(&state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Hooks WS").await;
    let channel = seed_channel(&state, ws, owner_id, "hooked", false).await;

    let (admin_id, admin_email) = seed(&state, "hook-admin", false).await;
    add_ws_member(&state, ws, admin_id, "admin").await;
    let admin_token = login(&app, &admin_email, PASSWORD).await;

    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/hooks"),
        Some(&admin_token),
        Some(incoming_hook(channel, "helper-bot")),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn plain_member_cannot_create_hook(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _) = seed(&state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Hooks WS").await;
    let channel = seed_channel(&state, ws, owner_id, "hooked", false).await;

    let (member_id, member_email) = seed(&state, "hook-member", false).await;
    add_ws_member(&state, ws, member_id, "member").await;
    let member_token = login(&app, &member_email, PASSWORD).await;

    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/hooks"),
        Some(&member_token),
        Some(incoming_hook(channel, "nope-bot")),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "member lacks Admin role");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn create_hook_without_token_is_unauthorized(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _) = seed(&state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Hooks WS").await;
    let channel = seed_channel(&state, ws, owner_id, "hooked", false).await;

    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/hooks"),
        None,
        Some(incoming_hook(channel, "anon-bot")),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn create_hook_missing_required_field_is_unprocessable(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Hooks WS").await;

    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/hooks"),
        Some(&token),
        Some(json!({ "name": "no-type" })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn list_hooks_redacts_secrets(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Hooks WS").await;
    let ch = seed_channel(&state, ws, owner_id, "deploys", false).await;

    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/hooks"),
        Some(&token),
        Some(json!({
            "hook_type": "outgoing_webhook",
            "name": "out-hook",
            "config": {
                "url": "https://example.test/out",
                "channel_ids": [ch],
                "secret": "s3cr3t",
                "token": "abc123"
            }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = send(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{ws}/hooks"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let arr = body["data"].as_array().expect("data is array");
    assert_eq!(arr.len(), 1, "one hook listed: {body:?}");
    let cfg = &arr[0]["config"];
    assert_eq!(cfg["secret"], "***", "secret redacted");
    assert_eq!(cfg["token"], "***", "token redacted");
    assert_eq!(
        cfg["url"], "https://example.test/out",
        "non-secret left intact"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn member_cannot_list_hooks(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _) = seed(&state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Hooks WS").await;

    let (member_id, member_email) = seed(&state, "hook-member", false).await;
    add_ws_member(&state, ws, member_id, "member").await;
    let member_token = login(&app, &member_email, PASSWORD).await;

    let (status, _) = send(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{ws}/hooks"),
        Some(&member_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn list_hooks_without_token_is_unauthorized(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _) = seed(&state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Hooks WS").await;

    let (status, _) = send(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{ws}/hooks"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn get_hook_by_id_redacts_secrets(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Hooks WS").await;
    let ch = seed_channel(&state, ws, owner_id, "alerts", false).await;

    let (status, created) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/hooks"),
        Some(&token),
        Some(json!({
            "hook_type": "incoming_webhook",
            "name": "single-hook",
            "config": { "apiKey": "k-123", "channel_id": ch }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let hook_id = created["id"].as_str().expect("hook id");

    let (status, body) = send(
        &app,
        "GET",
        &format!("/api/v1/hooks/{hook_id}"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["id"], hook_id);
    assert_eq!(body["config"]["apiKey"], "***", "apiKey redacted");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn get_hook_unknown_id_is_not_found(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (_owner_id, _, token) = seed_and_login(&app, &state, "hook-owner", false).await;

    let missing = uuid::Uuid::new_v4();
    let (status, _) = send(
        &app,
        "GET",
        &format!("/api/v1/hooks/{missing}"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn get_hook_by_non_admin_member_is_forbidden(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Hooks WS").await;
    let channel = seed_channel(&state, ws, owner_id, "hooked", false).await;

    let (status, created) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/hooks"),
        Some(&owner_token),
        Some(incoming_hook(channel, "guarded-bot")),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let hook_id = created["id"].as_str().expect("hook id");

    let (member_id, member_email) = seed(&state, "hook-member", false).await;
    add_ws_member(&state, ws, member_id, "member").await;
    let member_token = login(&app, &member_email, PASSWORD).await;

    let (status, _) = send(
        &app,
        "GET",
        &format!("/api/v1/hooks/{hook_id}"),
        Some(&member_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn get_hook_by_outsider_is_forbidden(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Hooks WS").await;
    let channel = seed_channel(&state, ws, owner_id, "hooked", false).await;

    let (status, created) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/hooks"),
        Some(&owner_token),
        Some(incoming_hook(channel, "outsider-bot")),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let hook_id = created["id"].as_str().expect("hook id");

    let (_outsider_id, _, outsider_token) =
        seed_and_login(&app, &state, "hook-outsider", false).await;
    let (status, _) = send(
        &app,
        "GET",
        &format!("/api/v1/hooks/{hook_id}"),
        Some(&outsider_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn owner_can_delete_hook(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Hooks WS").await;
    let channel = seed_channel(&state, ws, owner_id, "hooked", false).await;

    let (status, created) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/hooks"),
        Some(&token),
        Some(incoming_hook(channel, "delete-me")),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let hook_id = created["id"].as_str().expect("hook id");

    let (status, _) = send(
        &app,
        "DELETE",
        &format!("/api/v1/hooks/{hook_id}"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _) = send(
        &app,
        "GET",
        &format!("/api/v1/hooks/{hook_id}"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn delete_hook_by_member_is_forbidden(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Hooks WS").await;
    let channel = seed_channel(&state, ws, owner_id, "hooked", false).await;

    let (status, created) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/hooks"),
        Some(&owner_token),
        Some(incoming_hook(channel, "protected-bot")),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let hook_id = created["id"].as_str().expect("hook id");

    let (member_id, member_email) = seed(&state, "hook-member", false).await;
    add_ws_member(&state, ws, member_id, "member").await;
    let member_token = login(&app, &member_email, PASSWORD).await;

    let (status, _) = send(
        &app,
        "DELETE",
        &format!("/api/v1/hooks/{hook_id}"),
        Some(&member_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn delete_hook_unknown_id_is_not_found(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (_owner_id, _, token) = seed_and_login(&app, &state, "hook-owner", false).await;

    let missing = uuid::Uuid::new_v4();
    let (status, _) = send(
        &app,
        "DELETE",
        &format!("/api/v1/hooks/{missing}"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn delete_hook_without_token_is_unauthorized(pool: PgPool) {
    let (app, _state) = app_and_state(pool).await;
    let missing = uuid::Uuid::new_v4();
    let (status, _) = send(
        &app,
        "DELETE",
        &format!("/api/v1/hooks/{missing}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn reveal_returns_the_full_incoming_url_that_list_redacts(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Reveal WS").await;
    let ch = seed_channel(&state, ws, owner_id, "alerts", false).await;

    let (_, created) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/hooks"),
        Some(&token),
        Some(json!({
            "hook_type": "incoming_webhook",
            "name": "CI",
            "config": { "channel_id": ch }
        })),
    )
    .await;
    let hook_id = created["id"].as_str().expect("hook id").to_string();
    let minted = created["config"]["token"]
        .as_str()
        .expect("token")
        .to_string();

    let (_, listed) = send(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{ws}/hooks"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(
        listed["data"][0]["config"]["token"], "***",
        "listing must keep the token hidden: {listed:?}"
    );

    let (status, revealed) = send(
        &app,
        "POST",
        &format!("/api/v1/hooks/{hook_id}/reveal"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "reveal: {revealed:?}");
    assert_eq!(revealed["config"]["token"], minted);
    assert_eq!(
        revealed["incoming_url"],
        format!("http://localhost/api/v1/hooks/incoming/{minted}"),
        "reveal returns a ready-to-paste URL: {revealed:?}"
    );

    let audited: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM audit_log WHERE action = 'hook.revealed' AND resource_id = $1",
    )
    .bind(uuid::Uuid::parse_str(&hook_id).expect("uuid"))
    .fetch_one(&state.pool)
    .await
    .expect("count audit rows");
    assert_eq!(audited.0, 1, "revealing a secret must be audited");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn rotate_replaces_the_incoming_token_and_retires_the_old_one(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Rotate WS").await;
    let ch = seed_channel(&state, ws, owner_id, "alerts", false).await;

    let (_, created) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/hooks"),
        Some(&token),
        Some(json!({
            "hook_type": "incoming_webhook",
            "name": "CI",
            "config": { "channel_id": ch }
        })),
    )
    .await;
    let hook_id = created["id"].as_str().expect("hook id").to_string();
    let old_token = created["config"]["token"]
        .as_str()
        .expect("token")
        .to_string();

    let (status, rotated) = send(
        &app,
        "POST",
        &format!("/api/v1/hooks/{hook_id}/rotate"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "rotate: {rotated:?}");
    let new_token = rotated["config"]["token"].as_str().expect("new token");
    assert_ne!(new_token, old_token, "rotation must mint a fresh token");

    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/hooks/incoming/{old_token}"),
        None,
        Some(json!({ "text": "posted with the retired token" })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "the old token must stop working"
    );

    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/hooks/incoming/{new_token}"),
        None,
        Some(json!({ "text": "posted with the fresh token" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the new token must work");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn reveal_and_rotate_refuse_a_plain_member(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Hook Guard WS").await;
    let ch = seed_channel(&state, ws, owner_id, "alerts", false).await;

    let (_, created) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/hooks"),
        Some(&token),
        Some(json!({
            "hook_type": "incoming_webhook",
            "name": "CI",
            "config": { "channel_id": ch }
        })),
    )
    .await;
    let hook_id = created["id"].as_str().expect("hook id").to_string();

    let (member_id, _, member_token) = seed_and_login(&app, &state, "hook-member", false).await;
    add_ws_member(&state, ws, member_id, "member").await;

    for route in ["reveal", "rotate"] {
        let (status, _) = send(
            &app,
            "POST",
            &format!("/api/v1/hooks/{hook_id}/{route}"),
            Some(&member_token),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "member cannot {route}");

        let (status, _) = send(
            &app,
            "POST",
            &format!("/api/v1/hooks/{hook_id}/{route}"),
            None,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "anon cannot {route}");
    }

    let unknown = uuid::Uuid::new_v4();
    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/hooks/{unknown}/reveal"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn outgoing_webhook_gets_a_generated_secret_and_a_validated_url(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Outgoing WS").await;
    let ch = seed_channel(&state, ws, owner_id, "deploys", false).await;

    let (status, created) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/hooks"),
        Some(&token),
        Some(json!({
            "hook_type": "outgoing_webhook",
            "name": "Deploy bot",
            "config": { "url": "https://example.com/hooks/chat", "channel_ids": [ch] }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "create outgoing hook: {created:?}");
    let secret = created["config"]["secret"]
        .as_str()
        .expect("a secret is minted for signing");
    assert!(!secret.is_empty());

    let hook_id = created["id"].as_str().expect("hook id").to_string();
    let (_, rotated) = send(
        &app,
        "POST",
        &format!("/api/v1/hooks/{hook_id}/rotate"),
        Some(&token),
        None,
    )
    .await;
    assert_ne!(
        rotated["config"]["secret"].as_str().expect("new secret"),
        secret,
        "rotation must replace the signing secret"
    );
    assert!(
        rotated["incoming_url"].is_null(),
        "an outgoing hook has no incoming URL: {rotated:?}"
    );

    let (status, body) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/hooks"),
        Some(&token),
        Some(json!({
            "hook_type": "outgoing_webhook",
            "name": "Internal",
            "config": { "url": "ftp://example.com/steal", "channel_ids": [ch] }
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "only http(s) targets are accepted: {body:?}"
    );

    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/hooks"),
        Some(&token),
        Some(json!({ "hook_type": "outgoing_webhook", "name": "No URL" })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "url is required");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn outgoing_webhook_requires_a_channel_scope(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Scope WS").await;

    for config in [
        json!({ "url": "https://example.com/out" }),
        json!({ "url": "https://example.com/out", "channel_ids": [] }),
        json!({ "url": "https://example.com/out", "channel_ids": ["not-a-uuid"] }),
    ] {
        let (status, body) = send(
            &app,
            "POST",
            &format!("/api/v1/workspaces/{ws}/hooks"),
            Some(&token),
            Some(json!({
                "hook_type": "outgoing_webhook",
                "name": "Unscoped",
                "config": config
            })),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "an outgoing webhook must name the channels it may read: {body:?}"
        );
    }
}

#[test_macros::db_test(migrations = "../migrations")]
async fn outgoing_webhook_cannot_be_scoped_to_a_foreign_channel(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Scope WS").await;
    let other_ws = seed_workspace(&state, owner_id, "Other WS").await;
    let foreign = seed_channel(&state, other_ws, owner_id, "elsewhere", false).await;

    let (status, body) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/hooks"),
        Some(&token),
        Some(json!({
            "hook_type": "outgoing_webhook",
            "name": "Cross tenant",
            "config": { "url": "https://example.com/out", "channel_ids": [foreign] }
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "a hook must not reach into another workspace: {body:?}"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn attaching_a_hook_to_a_private_channel_needs_membership(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _) = seed(&state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Private WS").await;
    let secret_channel = seed_channel(&state, ws, owner_id, "leadership", true).await;

    let (admin_id, admin_email) = seed(&state, "hook-admin", false).await;
    add_ws_member(&state, ws, admin_id, "admin").await;
    let admin_token = login(&app, &admin_email, PASSWORD).await;

    let (status, body) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/hooks"),
        Some(&admin_token),
        Some(json!({
            "hook_type": "outgoing_webhook",
            "name": "Eavesdropper",
            "config": { "url": "https://example.com/out", "channel_ids": [secret_channel] }
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "an admin outside a private channel must not forward it off the instance: {body:?}"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn hooked_channels_are_listed_for_every_member(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Indicator WS").await;
    let hooked = seed_channel(&state, ws, owner_id, "deploys", false).await;
    let quiet = seed_channel(&state, ws, owner_id, "random", false).await;

    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/hooks"),
        Some(&token),
        Some(json!({
            "hook_type": "outgoing_webhook",
            "name": "Deploy bot",
            "config": { "url": "https://example.com/out", "channel_ids": [hooked] }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (member_id, member_email) = seed(&state, "hook-member", false).await;
    add_ws_member(&state, ws, member_id, "member").await;
    let member_token = login(&app, &member_email, PASSWORD).await;

    let (status, body) = send(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{ws}/hooks/channels"),
        Some(&member_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    let ids: Vec<&str> = body["channel_ids"]
        .as_array()
        .expect("channel_ids array")
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(
        ids.contains(&hooked.to_string().as_str()),
        "a member has to be able to see that the channel is forwarded: {body:?}"
    );
    assert!(
        !ids.contains(&quiet.to_string().as_str()),
        "an unhooked channel must not be flagged: {body:?}"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn outgoing_hooks_only_match_their_own_channel(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Match WS").await;
    let hooked = seed_channel(&state, ws, owner_id, "deploys", false).await;
    let quiet = seed_channel(&state, ws, owner_id, "random", false).await;

    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/hooks"),
        Some(&token),
        Some(json!({
            "hook_type": "outgoing_webhook",
            "name": "Deploy bot",
            "config": { "url": "https://example.com/out", "channel_ids": [hooked] }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let matched = state
        .hook_repo
        .list_active_outgoing_hooks_for_channel(ws, hooked)
        .await
        .expect("lookup");
    assert_eq!(matched.len(), 1, "the scoped channel fires the hook");

    let unmatched = state
        .hook_repo
        .list_active_outgoing_hooks_for_channel(ws, quiet)
        .await
        .expect("lookup");
    assert!(
        unmatched.is_empty(),
        "a channel outside the scope must never reach the webhook"
    );
}

/// An integration posting into an announcement channel is the normal case — a
/// release feed is exactly what such a channel is for. The hook's own scoping
/// (CS-019) is what decides it, not the human posting policy.
#[sqlx::test(migrations = "../migrations")]
async fn an_incoming_webhook_still_posts_into_an_announcement_channel(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "hook-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Releases").await;
    let ch_id = seed_channel(&state, ws_id, owner_id, "releases", false).await;

    let (status, hook) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/hooks"),
        Some(&owner_token),
        Some(json!({
            "hook_type": "incoming_webhook",
            "name": "CI",
            "config": { "channel_id": ch_id }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{hook:?}");
    let token = hook["config"]["token"].as_str().expect("token").to_string();

    let (status, _) = send(
        &app,
        "PATCH",
        &format!("/api/v1/channels/{ch_id}"),
        Some(&owner_token),
        Some(json!({ "post_policy": "moderators" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = send(
        &app,
        "POST",
        &format!("/api/v1/hooks/incoming/{token}"),
        None,
        Some(json!({ "text": "build 42 shipped" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the hook is not a person: {body:?}");

    let posted: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM messages WHERE channel_id = $1 AND metadata ? 'bot'",
    )
    .bind(ch_id)
    .fetch_one(&state.pool)
    .await
    .expect("count");
    assert_eq!(posted, 1);
}

async fn hook_state(state: &crate::state::AppState, id: &str) -> (bool, Option<String>) {
    sqlx::query_as("SELECT is_active, disabled_reason FROM hooks WHERE id = $1::uuid")
        .bind(id)
        .fetch_one(&state.pool)
        .await
        .expect("hook row")
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_hook_stops_when_its_creator_can_no_longer_read_its_channel(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Lost WS").await;
    let secret = seed_channel(&state, ws, owner_id, "secret", true).await;
    let (admin_id, _, admin) = seed_and_login(&app, &state, "hook-admin", false).await;
    add_ws_member(&state, ws, admin_id, "admin").await;
    state
        .workspace_service
        .repo()
        .add_channel_member(
            secret,
            admin_id,
            &crate::workspace::models::ChannelRole::Member,
        )
        .await
        .expect("join");

    let (status, hook) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/hooks"),
        Some(&admin),
        Some(json!({
            "hook_type": "outgoing_webhook",
            "name": "Mirror",
            "config": { "url": "https://example.com/out", "channel_ids": [secret] }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{hook:?}");
    let id = hook["id"].as_str().unwrap();

    assert_eq!(
        crate::hooks::executor::hooks_to_fire(&state, ws, secret)
            .await
            .hooks
            .len(),
        1
    );

    state
        .workspace_service
        .repo()
        .remove_channel_member(secret, admin_id)
        .await
        .expect("leave");
    assert!(
        crate::hooks::executor::hooks_to_fire(&state, ws, secret)
            .await
            .hooks
            .is_empty(),
        "a private channel's messages stop leaving once its hook's creator cannot read them"
    );
    assert_eq!(
        hook_state(&state, id).await,
        (
            false,
            Some("Its creator can no longer read the channel".to_string())
        )
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn an_admin_hook_stops_when_its_creator_is_no_longer_an_admin(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Demoted WS").await;
    let ch = seed_channel(&state, ws, owner_id, "deploys", false).await;
    let (admin_id, _, admin) = seed_and_login(&app, &state, "hook-admin", false).await;
    add_ws_member(&state, ws, admin_id, "admin").await;

    let (status, hook) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/hooks"),
        Some(&admin),
        Some(json!({
            "hook_type": "outgoing_webhook",
            "name": "Mirror",
            "config": { "url": "https://example.com/out", "channel_ids": [ch] }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{hook:?}");
    let id = hook["id"].as_str().unwrap();
    assert_eq!(
        crate::hooks::executor::hooks_to_fire(&state, ws, ch)
            .await
            .hooks
            .len(),
        1
    );

    sqlx::query(
        "UPDATE workspace_members SET role = 'member' WHERE workspace_id = $1 AND user_id = $2",
    )
    .bind(ws)
    .bind(admin_id)
    .execute(&state.pool)
    .await
    .expect("demote");

    assert!(
        crate::hooks::executor::hooks_to_fire(&state, ws, ch)
            .await
            .hooks
            .is_empty(),
        "a member cannot make an outgoing webhook, so one made as an admin stops with the role"
    );
    assert_eq!(
        hook_state(&state, id).await,
        (
            false,
            Some("Its creator is no longer allowed to make it".to_string())
        )
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn an_incoming_webhook_from_a_suspended_creator_posts_nothing(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Suspended WS").await;
    let ch = seed_channel(&state, ws, owner_id, "deploys", false).await;
    let (status, hook) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/hooks"),
        Some(&token),
        Some(incoming_hook(ch, "deploy-bot")),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{hook:?}");
    let webhook_token = hook["config"]["token"].as_str().unwrap().to_string();

    sqlx::query("UPDATE users SET status = 'suspended' WHERE id = $1")
        .bind(owner_id)
        .execute(&state.pool)
        .await
        .expect("suspend");

    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/hooks/incoming/{webhook_token}"),
        None,
        Some(json!({ "text": "still here?" })),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let posted: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM messages WHERE channel_id = $1")
        .bind(ch)
        .fetch_one(&state.pool)
        .await
        .unwrap();
    assert_eq!(posted, 0);
    assert_eq!(
        hook_state(&state, hook["id"].as_str().unwrap()).await,
        (
            false,
            Some("Its creator's account is suspended".to_string())
        )
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn suspending_someone_turns_off_their_hooks_and_says_who_did(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner) = seed_and_login(&app, &state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Suspend WS").await;
    let ch = seed_channel(&state, ws, owner_id, "deploys", false).await;
    let (instance_admin, _, admin_token) =
        seed_and_login(&app, &state, "hook-instance-admin", true).await;
    let (status, hook) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/hooks"),
        Some(&owner),
        Some(incoming_hook(ch, "deploy-bot")),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{hook:?}");
    let id = hook["id"].as_str().unwrap();

    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/admin/users/{owner_id}/suspend"),
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        hook_state(&state, id).await,
        (
            false,
            Some("Its creator's account is suspended".to_string())
        )
    );
    let audited: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_log WHERE action = 'hook.disabled' AND user_id = $1 AND resource_id = $2::uuid",
    )
    .bind(instance_admin)
    .bind(id)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert_eq!(audited, 1);

    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/admin/users/{owner_id}/activate"),
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        !hook_state(&state, id).await.0,
        "activating the account does not turn its integrations back on"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn removing_someone_from_the_workspace_turns_off_their_hooks(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner) = seed_and_login(&app, &state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Removed WS").await;
    let ch = seed_channel(&state, ws, owner_id, "deploys", false).await;
    let (admin_id, _, admin) = seed_and_login(&app, &state, "hook-admin", false).await;
    add_ws_member(&state, ws, admin_id, "admin").await;
    let (status, hook) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/hooks"),
        Some(&admin),
        Some(json!({
            "hook_type": "outgoing_webhook",
            "name": "Mirror",
            "config": { "url": "https://example.com/out", "channel_ids": [ch] }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{hook:?}");

    let (status, _) = send(
        &app,
        "DELETE",
        &format!("/api/v1/workspaces/{ws}/members/{admin_id}"),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        hook_state(&state, hook["id"].as_str().unwrap()).await,
        (false, Some("Its creator left the workspace".to_string()))
    );
    assert!(crate::hooks::executor::hooks_to_fire(&state, ws, ch)
        .await
        .hooks
        .is_empty());
}

#[test_macros::db_test(migrations = "../migrations")]
async fn an_admin_turns_a_stopped_hook_back_on_and_owns_it(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner) = seed_and_login(&app, &state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Revived WS").await;
    let ch = seed_channel(&state, ws, owner_id, "deploys", false).await;
    let (admin_id, _, admin) = seed_and_login(&app, &state, "hook-admin", false).await;
    add_ws_member(&state, ws, admin_id, "admin").await;

    let (status, hook) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/hooks"),
        Some(&admin),
        Some(json!({
            "hook_type": "outgoing_webhook",
            "name": "Mirror",
            "config": { "url": "https://example.com/out", "channel_ids": [ch] }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{hook:?}");
    let id = hook["id"].as_str().unwrap();
    sqlx::query(
        "UPDATE workspace_members SET role = 'member' WHERE workspace_id = $1 AND user_id = $2",
    )
    .bind(ws)
    .bind(admin_id)
    .execute(&state.pool)
    .await
    .expect("demote");
    assert!(crate::hooks::executor::hooks_to_fire(&state, ws, ch)
        .await
        .hooks
        .is_empty());
    assert!(!hook_state(&state, id).await.0);

    let route = format!("/api/v1/hooks/{id}");
    let on = json!({ "is_active": true });
    let (status, _) = send(&app, "PATCH", &route, Some(&admin), Some(on.clone())).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "a member may not make an outgoing webhook, so may not revive one"
    );
    let (_, _, outsider) = seed_and_login(&app, &state, "hook-outsider", false).await;
    let (status, _) = send(&app, "PATCH", &route, Some(&outsider), Some(on.clone())).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = send(
        &app,
        "PATCH",
        &route,
        Some(&owner),
        Some(json!({ "is_active": false })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    let (status, revived) = send(&app, "PATCH", &route, Some(&owner), Some(on)).await;
    assert_eq!(status, StatusCode::OK, "{revived:?}");
    let revived = &revived["hook"];
    assert_eq!(revived["is_active"], true);
    assert!(revived["disabled_reason"].is_null());
    assert_eq!(revived["created_by"], owner_id.to_string());
    assert_eq!(
        revived["config"]["secret"], "***",
        "redacted like every other hook read"
    );
    assert_eq!(hook_state(&state, id).await, (true, None));
    assert_eq!(
        crate::hooks::executor::hooks_to_fire(&state, ws, ch)
            .await
            .hooks
            .len(),
        1,
        "it fires again, as the admin who turned it on"
    );

    let audited: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_log WHERE action = 'hook.enabled' AND resource_id = $1::uuid",
    )
    .bind(id)
    .fetch_one(&state.pool)
    .await
    .expect("count audit");
    assert_eq!(audited, 1);
}

async fn outgoing_hook(
    app: &axum::Router,
    token: &str,
    ws: uuid::Uuid,
    ch: uuid::Uuid,
) -> uuid::Uuid {
    outgoing_hook_to(app, token, ws, ch, "https://example.com/out").await
}

async fn outgoing_hook_to(
    app: &axum::Router,
    token: &str,
    ws: uuid::Uuid,
    ch: uuid::Uuid,
    url: &str,
) -> uuid::Uuid {
    let (status, hook) = send(
        app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/hooks"),
        Some(token),
        Some(json!({
            "hook_type": "outgoing_webhook",
            "name": "Mirror",
            "config": { "url": url, "channel_ids": [ch] }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{hook:?}");
    hook["id"].as_str().expect("id").parse().expect("uuid")
}

async fn posted_in(
    state: &crate::state::AppState,
    ws: uuid::Uuid,
    ch: uuid::Uuid,
    author: uuid::Uuid,
) -> (uuid::Uuid, shared_events::Event) {
    let id = seed_message(state, ch, author, "hi").await;
    let event = shared_events::Event::new(
        "message.created",
        json!({ "id": id, "workspace_id": ws, "channel_id": ch, "content": "hi" }),
    );
    (id, event)
}

async fn forget_urls(state: &crate::state::AppState) {
    sqlx::query("UPDATE hooks SET config = config - 'url'")
        .execute(&state.pool)
        .await
        .expect("remove the urls");
}

type Execution = (
    Option<uuid::Uuid>,
    Option<String>,
    Option<serde_json::Value>,
    Option<i32>,
    Option<String>,
);

async fn executions(state: &crate::state::AppState, hook: uuid::Uuid) -> Vec<Execution> {
    sqlx::query_as(
        "SELECT event_id, event_type, payload, response_status, response_body
           FROM hook_executions WHERE hook_id = $1",
    )
    .bind(hook)
    .fetch_all(&state.pool)
    .await
    .expect("executions")
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_claimed_execution_is_skipped_on_redelivery(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Claimed WS").await;
    let ch = seed_channel(&state, ws, owner_id, "deploys", false).await;
    let hook = outgoing_hook(&app, &token, ws, ch).await;
    let (_, event) = posted_in(&state, ws, ch, owner_id).await;
    assert!(state
        .hook_repo
        .claim_execution(hook, event.id)
        .await
        .expect("claim"));

    let http = reqwest::Client::new();
    assert!(
        crate::hooks::executor::dispatch_delivery(&http, &state, &event).await,
        "whoever claimed it may have called the webhook, so there is nothing left to do"
    );
    assert_eq!(
        executions(&state, hook).await,
        [(
            Some(event.id),
            Some("pending".to_string()),
            None,
            None,
            None
        )]
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_webhook_that_could_not_be_claimed_is_tried_again_and_says_why_it_was_not_sent(
    pool: PgPool,
) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Retried WS").await;
    let ch = seed_channel(&state, ws, owner_id, "deploys", false).await;
    let hook = outgoing_hook(&app, &token, ws, ch).await;
    forget_urls(&state).await;
    let (_, event) = posted_in(&state, ws, ch, owner_id).await;
    let http = reqwest::Client::new();

    for table in ["hooks", "channel_members", "messages", "hook_executions"] {
        let handled = without_table(
            &state,
            table,
            crate::hooks::executor::dispatch_delivery(&http, &state, &event),
        )
        .await;
        assert!(!handled, "{table} could not be read");
        assert!(executions(&state, hook).await.is_empty(), "{table}");
    }

    assert!(crate::hooks::executor::dispatch_delivery(&http, &state, &event).await);
    let recorded = executions(&state, hook).await;
    assert_eq!(recorded.len(), 1);
    let (event_id, event_type, _, response_status, response_body) = &recorded[0];
    assert_eq!(*event_id, Some(event.id));
    assert_eq!(event_type.as_deref(), Some("message.created"));
    assert_eq!(*response_status, None);
    assert_eq!(
        response_body.as_deref(),
        Some("config.url missing or not a string")
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_message_deleted_before_the_retry_is_not_sent_to_a_webhook(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Deleted WS").await;
    let ch = seed_channel(&state, ws, owner_id, "deploys", false).await;
    let hook = outgoing_hook(&app, &token, ws, ch).await;
    let (message, event) = posted_in(&state, ws, ch, owner_id).await;
    let http = reqwest::Client::new();

    let handled = without_table(
        &state,
        "hook_executions",
        crate::hooks::executor::dispatch_delivery(&http, &state, &event),
    )
    .await;
    assert!(!handled);
    state
        .message_repo
        .soft_delete_message(message)
        .await
        .expect("delete");

    assert!(crate::hooks::executor::dispatch_delivery(&http, &state, &event).await);
    assert_eq!(
        executions(&state, hook).await,
        [(
            Some(event.id),
            Some("message.created".to_string()),
            Some(json!({ "id": message })),
            None,
            Some("not sent: the message was deleted first".to_string())
        )],
        "the log says why, without keeping the deleted text"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_retry_for_one_webhook_leaves_the_one_already_called_alone(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Two hooks WS").await;
    let ch = seed_channel(&state, ws, owner_id, "deploys", false).await;
    let called = outgoing_hook(&app, &token, ws, ch).await;
    let refused = outgoing_hook(&app, &token, ws, ch).await;
    forget_urls(&state).await;
    let (_, event) = posted_in(&state, ws, ch, owner_id).await;
    let http = reqwest::Client::new();

    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "CREATE FUNCTION refuse_claim() RETURNS trigger LANGUAGE plpgsql AS
         $$ BEGIN RAISE EXCEPTION 'refused'; END $$;
         CREATE TRIGGER refuse_claim BEFORE INSERT ON hook_executions
         FOR EACH ROW WHEN (NEW.hook_id = '{refused}') EXECUTE FUNCTION refuse_claim();"
    )))
    .execute(&state.pool)
    .await
    .expect("refuse one claim");
    assert!(!crate::hooks::executor::dispatch_delivery(&http, &state, &event).await);
    assert_eq!(executions(&state, called).await.len(), 1);
    assert!(executions(&state, refused).await.is_empty());

    sqlx::query("UPDATE hook_executions SET response_status = 200 WHERE hook_id = $1")
        .bind(called)
        .execute(&state.pool)
        .await
        .expect("mark it as called");
    let before = executions(&state, called).await;
    sqlx::query("DROP TRIGGER refuse_claim ON hook_executions")
        .execute(&state.pool)
        .await
        .expect("allow the claim");

    assert!(crate::hooks::executor::dispatch_delivery(&http, &state, &event).await);
    assert_eq!(executions(&state, called).await, before);
    assert_eq!(executions(&state, refused).await.len(), 1);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn an_outgoing_webhook_reaches_a_private_address_when_the_operator_allows_them(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    assert!(state.config.webhook_allow_private_targets);
    let (owner_id, _, token) = seed_and_login(&app, &state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Private WS").await;
    let ch = seed_channel(&state, ws, owner_id, "deploys", false).await;
    let receiver = super::interactions::fake_app().await;
    let hook = outgoing_hook_to(&app, &token, ws, ch, &receiver.url).await;
    let (message, event) = posted_in(&state, ws, ch, owner_id).await;
    let http = reqwest::Client::new();

    assert!(crate::hooks::executor::dispatch_delivery(&http, &state, &event).await);
    let sent = json!({ "id": message, "workspace_id": ws, "channel_id": ch, "content": "hi" });
    assert_eq!(
        receiver.payloads(),
        std::slice::from_ref(&sent),
        "the operator allowed private targets, so the one on this machine is called"
    );
    assert_eq!(
        executions(&state, hook).await,
        [(
            Some(event.id),
            Some("message.created".to_string()),
            Some(sent),
            Some(200),
            Some(String::new())
        )]
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn an_outgoing_webhook_to_a_private_address_is_saved_but_not_called_by_default(pool: PgPool) {
    let config = crate::config::AppConfig {
        webhook_allow_private_targets: false,
        ..test_config()
    };
    let (app, state) = app_and_state_with(pool, config).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "hook-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Strict WS").await;
    let ch = seed_channel(&state, ws, owner_id, "deploys", false).await;
    let receiver = super::interactions::fake_app().await;
    let hook = outgoing_hook_to(&app, &token, ws, ch, &receiver.url).await;
    let (_, event) = posted_in(&state, ws, ch, owner_id).await;
    let http = reqwest::Client::new();

    assert!(
        crate::hooks::executor::dispatch_delivery(&http, &state, &event).await,
        "a refused target is settled, not retried"
    );
    assert!(
        receiver.payloads().is_empty(),
        "nothing is sent to a private address the operator did not allow"
    );
    let recorded = executions(&state, hook).await;
    assert_eq!(recorded.len(), 1);
    let (event_id, event_type, _, response_status, response_body) = &recorded[0];
    assert_eq!(*event_id, Some(event.id));
    assert_eq!(event_type.as_deref(), Some("message.created"));
    assert_eq!(*response_status, None);
    assert_eq!(
        response_body.as_deref(),
        Some(
            "url failed SSRF validation: Bad request: url points at a disallowed \
             (private/loopback/link-local) address"
        ),
        "the log says why it was not sent"
    );
}
