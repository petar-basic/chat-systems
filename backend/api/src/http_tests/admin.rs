use super::common::*;
use axum::http::StatusCode;
use serde_json::json;
use sqlx::PgPool;

#[test_macros::db_test(migrations = "../migrations")]
async fn stats_as_admin_returns_200(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (_id, _email, token) = seed_and_login(&app, &state, "admin-stats", true).await;

    let (status, body) = send(&app, "GET", "/api/v1/admin/stats", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK, "stats: {body:?}");
    assert!(body["users"].is_number(), "stats body: {body:?}");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn stats_count_people_workspaces_messages_and_files(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (admin_id, _email, token) = seed_and_login(&app, &state, "admin-counts", true).await;
    let _ = seed(&state, "counted", false).await;
    let ws_id = seed_workspace(&state, admin_id, "Counted").await;
    let ch_id = seed_channel(&state, ws_id, admin_id, "counting", false).await;
    let messages_uri = format!("/api/v1/channels/{ch_id}/messages");
    for content in ["one", "two", "three"] {
        let (status, body) = send(
            &app,
            "POST",
            &messages_uri,
            Some(&token),
            Some(json!({ "content": content })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "send message: {body:?}");
    }

    let (status, body) = send(&app, "GET", "/api/v1/admin/stats", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK, "stats: {body:?}");
    assert_eq!(body["users"], 2, "stats body: {body:?}");
    assert_eq!(body["workspaces"], 1, "stats body: {body:?}");
    assert_eq!(body["messages"], 3, "stats body: {body:?}");
    assert_eq!(body["files"], 0, "stats body: {body:?}");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn stats_without_token_returns_401(pool: PgPool) {
    let (app, _state) = app_and_state(pool).await;
    let (status, _body) = send(&app, "GET", "/api/v1/admin/stats", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn stats_as_non_admin_returns_403(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (_id, _email, token) = seed_and_login(&app, &state, "stats-nonadmin", false).await;

    let (status, _body) = send(&app, "GET", "/api/v1/admin/stats", Some(&token), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn health_as_admin_returns_200(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (_id, _email, token) = seed_and_login(&app, &state, "admin-health", true).await;

    let (status, body) = send(&app, "GET", "/api/v1/admin/health", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK, "health: {body:?}");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn health_as_non_admin_returns_403(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (_id, _email, token) = seed_and_login(&app, &state, "health-nonadmin", false).await;

    let (status, _body) = send(&app, "GET", "/api/v1/admin/health", Some(&token), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn list_users_as_admin_returns_200(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (_id, _email, token) = seed_and_login(&app, &state, "admin-listusers", true).await;
    let _ = seed(&state, "listed-a", false).await;
    let _ = seed(&state, "listed-b", false).await;

    let (status, body) = send(&app, "GET", "/api/v1/admin/users", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK, "list_users: {body:?}");
    assert!(body["data"].is_array(), "list_users body: {body:?}");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn list_users_paginated_returns_200(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (_id, _email, token) = seed_and_login(&app, &state, "admin-listpage", true).await;
    let _ = seed(&state, "page-a", false).await;
    let _ = seed(&state, "page-b", false).await;

    let (status, body) = send(
        &app,
        "GET",
        "/api/v1/admin/users?limit=1&offset=0",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "list_users paginated: {body:?}");
    let data = body["data"].as_array().expect("data array");
    assert_eq!(data.len(), 1, "limit=1 should yield one row: {body:?}");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn list_users_without_token_returns_401(pool: PgPool) {
    let (app, _state) = app_and_state(pool).await;
    let (status, _body) = send(&app, "GET", "/api/v1/admin/users", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn list_users_as_non_admin_returns_403(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (_id, _email, token) = seed_and_login(&app, &state, "listusers-nonadmin", false).await;

    let (status, _body) = send(&app, "GET", "/api/v1/admin/users", Some(&token), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn suspend_user_as_admin_returns_200(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (_admin_id, _email, token) = seed_and_login(&app, &state, "admin-suspend", true).await;
    let (target_id, _target_email) = seed(&state, "suspend-target", false).await;

    let uri = format!("/api/v1/admin/users/{target_id}/suspend");
    let (status, body) = send(&app, "POST", &uri, Some(&token), None).await;
    assert_eq!(status, StatusCode::OK, "suspend: {body:?}");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn activate_user_as_admin_returns_200(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (_admin_id, _email, token) = seed_and_login(&app, &state, "admin-activate", true).await;
    let (target_id, _target_email) = seed(&state, "activate-target", false).await;

    let suspend_uri = format!("/api/v1/admin/users/{target_id}/suspend");
    let (s_status, _s_body) = send(&app, "POST", &suspend_uri, Some(&token), None).await;
    assert_eq!(s_status, StatusCode::OK);

    let activate_uri = format!("/api/v1/admin/users/{target_id}/activate");
    let (status, body) = send(&app, "POST", &activate_uri, Some(&token), None).await;
    assert_eq!(status, StatusCode::OK, "activate: {body:?}");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn an_account_nobody_ever_signed_up_for_comes_back_waiting_for_its_invite(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (_admin_id, _email, token) = seed_and_login(&app, &state, "admin-imported", true).await;
    let imported = state
        .auth_service
        .repo()
        .create(&unique_email("slack-import"), None, None, false)
        .await
        .expect("imported account");
    sqlx::query("UPDATE users SET status = 'suspended' WHERE id = $1")
        .bind(imported.id)
        .execute(&state.pool)
        .await
        .expect("suspend");

    let uri = format!("/api/v1/admin/users/{}/activate", imported.id);
    let (status, body) = send(&app, "POST", &uri, Some(&token), None).await;
    assert_eq!(status, StatusCode::OK, "activate: {body:?}");

    let now: String = sqlx::query_scalar("SELECT status::text FROM users WHERE id = $1")
        .bind(imported.id)
        .fetch_one(&state.pool)
        .await
        .expect("status");
    assert_eq!(now, "pending", "an account with no way in is not active");

    state
        .auth_service
        .complete_registration(imported.id, "newpassword123", "Came Back")
        .await
        .expect("the invite still finishes the sign-up");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn suspended_user_live_access_token_is_revoked(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (_admin_id, _email, admin_token) = seed_and_login(&app, &state, "admin-revoke", true).await;
    let (target_id, _t_email, target_token) =
        seed_and_login(&app, &state, "revoke-target", false).await;

    let (pre, _b) = send(&app, "GET", "/api/v1/workspaces", Some(&target_token), None).await;
    assert_eq!(pre, StatusCode::OK, "token valid before suspension");

    let suspend_uri = format!("/api/v1/admin/users/{target_id}/suspend");
    let (s, _b) = send(&app, "POST", &suspend_uri, Some(&admin_token), None).await;
    assert_eq!(s, StatusCode::OK);

    let (post, _b) = send(&app, "GET", "/api/v1/workspaces", Some(&target_token), None).await;
    assert_eq!(
        post,
        StatusCode::UNAUTHORIZED,
        "suspended user's still-unexpired access token must be rejected"
    );

    let activate_uri = format!("/api/v1/admin/users/{target_id}/activate");
    let (a, _b) = send(&app, "POST", &activate_uri, Some(&admin_token), None).await;
    assert_eq!(a, StatusCode::OK);

    let (after, _b) = send(&app, "GET", "/api/v1/workspaces", Some(&target_token), None).await;
    assert_eq!(after, StatusCode::OK, "reactivated user regains access");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn suspend_user_without_token_returns_401(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (target_id, _target_email) = seed(&state, "suspend-noauth", false).await;

    let uri = format!("/api/v1/admin/users/{target_id}/suspend");
    let (status, _body) = send(&app, "POST", &uri, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn suspend_user_as_non_admin_returns_403(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (_id, _email, token) = seed_and_login(&app, &state, "suspend-nonadmin", false).await;
    let (target_id, _target_email) = seed(&state, "suspend-target2", false).await;

    let uri = format!("/api/v1/admin/users/{target_id}/suspend");
    let (status, _body) = send(&app, "POST", &uri, Some(&token), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn activate_user_as_non_admin_returns_403(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (_id, _email, token) = seed_and_login(&app, &state, "activate-nonadmin", false).await;
    let (target_id, _target_email) = seed(&state, "activate-target2", false).await;

    let uri = format!("/api/v1/admin/users/{target_id}/activate");
    let (status, _body) = send(&app, "POST", &uri, Some(&token), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn update_instance_role_as_admin_returns_200(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (_admin_id, _email, token) = seed_and_login(&app, &state, "admin-role", true).await;
    let (target_id, _target_email) = seed(&state, "role-target", false).await;

    let uri = format!("/api/v1/admin/users/{target_id}/instance-role");
    let (status, body) = send(
        &app,
        "PATCH",
        &uri,
        Some(&token),
        Some(json!({ "role": "admin" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "update_instance_role: {body:?}");
    assert_eq!(body["role"], "admin", "role body: {body:?}");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn update_instance_role_bad_body_returns_422(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (_admin_id, _email, token) = seed_and_login(&app, &state, "admin-rolebad", true).await;
    let (target_id, _target_email) = seed(&state, "rolebad-target", false).await;

    let uri = format!("/api/v1/admin/users/{target_id}/instance-role");
    let (status, _body) = send(&app, "PATCH", &uri, Some(&token), Some(json!({}))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn update_instance_role_without_token_returns_401(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (target_id, _target_email) = seed(&state, "role-noauth", false).await;

    let uri = format!("/api/v1/admin/users/{target_id}/instance-role");
    let (status, _body) = send(&app, "PATCH", &uri, None, Some(json!({ "role": "admin" }))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn update_instance_role_as_non_admin_returns_403(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (_id, _email, token) = seed_and_login(&app, &state, "role-nonadmin", false).await;
    let (target_id, _target_email) = seed(&state, "role-target2", false).await;

    let uri = format!("/api/v1/admin/users/{target_id}/instance-role");
    let (status, _body) = send(
        &app,
        "PATCH",
        &uri,
        Some(&token),
        Some(json!({ "role": "admin" })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn list_workspaces_as_admin_returns_200(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (admin_id, _email, token) = seed_and_login(&app, &state, "admin-listws", true).await;
    let _ws = seed_workspace(&state, admin_id, "Admin WS").await;

    let (status, body) = send(&app, "GET", "/api/v1/admin/workspaces", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK, "list_workspaces: {body:?}");
    assert!(body["data"].is_array(), "list_workspaces body: {body:?}");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn list_workspaces_without_token_returns_401(pool: PgPool) {
    let (app, _state) = app_and_state(pool).await;
    let (status, _body) = send(&app, "GET", "/api/v1/admin/workspaces", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn list_workspaces_as_non_admin_returns_403(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (_id, _email, token) = seed_and_login(&app, &state, "listws-nonadmin", false).await;

    let (status, _body) = send(&app, "GET", "/api/v1/admin/workspaces", Some(&token), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn delete_workspace_as_admin_returns_200(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (admin_id, _email, token) = seed_and_login(&app, &state, "admin-delws", true).await;
    let ws_id = seed_workspace(&state, admin_id, "Doomed WS").await;

    let uri = format!("/api/v1/admin/workspaces/{ws_id}");
    let (status, body) = send(&app, "DELETE", &uri, Some(&token), None).await;
    assert_eq!(status, StatusCode::OK, "delete_workspace: {body:?}");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn delete_workspace_without_token_returns_401(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _email) = seed(&state, "delws-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Survives WS").await;

    let uri = format!("/api/v1/admin/workspaces/{ws_id}");
    let (status, _body) = send(&app, "DELETE", &uri, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn delete_workspace_as_non_admin_returns_403(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _email, token) = seed_and_login(&app, &state, "delws-nonadmin", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Protected WS").await;

    let uri = format!("/api/v1/admin/workspaces/{ws_id}");
    let (status, _body) = send(&app, "DELETE", &uri, Some(&token), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_demoted_instance_admin_is_refused_at_once_with_the_token_they_hold(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (_, _, admin) = seed_and_login(&app, &state, "demoter", true).await;
    let (demoted_id, _, held) = seed_and_login(&app, &state, "demoted", true).await;
    let (status, _) = send(&app, "GET", "/api/v1/admin/stats", Some(&held), None).await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = send(
        &app,
        "PATCH",
        &format!("/api/v1/admin/users/{demoted_id}/instance-role"),
        Some(&admin),
        Some(json!({ "role": "member" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");

    let (status, _) = send(&app, "GET", "/api/v1/admin/stats", Some(&held), None).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "the role is read from the account, not from the token"
    );
}

async fn allow_other_servers(
    app: &axum::Router,
    token: &str,
    on: bool,
) -> (StatusCode, serde_json::Value) {
    send(
        app,
        "PATCH",
        "/api/v1/admin/settings",
        Some(token),
        Some(json!({ "other_servers_allowed": on })),
    )
    .await
}

#[test_macros::db_test(migrations = "../migrations")]
async fn an_instance_admin_keeps_everyone_to_this_server_and_the_sign_in_page_hears_it(
    pool: PgPool,
) {
    let (app, state) = app_and_state(pool).await;
    let (_, _, admin) = seed_and_login(&app, &state, "servers-admin", true).await;
    let (_, _, member) = seed_and_login(&app, &state, "servers-member", false).await;

    let (_, info) = send(&app, "GET", "/api/v1/instance/info", None, None).await;
    assert_eq!(
        info["other_servers_allowed"], true,
        "an instance starts as it was"
    );

    let (status, _) = allow_other_servers(&app, &member, false).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, settings) = allow_other_servers(&app, &admin, false).await;
    assert_eq!(status, StatusCode::OK, "{settings:?}");
    assert_eq!(settings["other_servers_allowed"], false);
    assert_eq!(settings["email_code_sign_in"], true);
    let (_, info) = send(&app, "GET", "/api/v1/instance/info", None, None).await;
    assert_eq!(info["other_servers_allowed"], false);

    let details: serde_json::Value = sqlx::query_scalar(
        "SELECT details FROM audit_log WHERE action = 'instance.settings_changed'",
    )
    .fetch_one(&state.pool)
    .await
    .expect("audited");
    assert_eq!(details, json!({ "other_servers_allowed": false }));

    let (status, settings) = send(
        &app,
        "PATCH",
        "/api/v1/admin/settings",
        Some(&admin),
        Some(json!({ "email_code_sign_in": false })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        settings["other_servers_allowed"], false,
        "another setting leaves it alone"
    );

    let (status, settings) = allow_other_servers(&app, &admin, true).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(settings["other_servers_allowed"], true);
}
