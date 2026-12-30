use axum::http::StatusCode;
use serde_json::json;
use sqlx::PgPool;

use super::common::*;

#[test_macros::db_test(migrations = "../migrations")]
async fn list_workspaces_requires_auth_and_returns_data(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "ws-list", false).await;
    seed_workspace(&state, owner_id, "List WS").await;

    let (status, _) = send(&app, "GET", "/api/v1/workspaces", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, body) = send(&app, "GET", "/api/v1/workspaces", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body["data"].is_array(),
        "expected data array, got: {body:?}"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn create_workspace_happy_path(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (_, _, token) = seed_and_login(&app, &state, "ws-create", true).await;

    let (status, body) = send(
        &app,
        "POST",
        "/api/v1/workspaces",
        Some(&token),
        Some(json!({ "name": format!("Create WS {}", uuid_suffix()) })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "create workspace: {body:?}");
    assert!(body["id"].is_string(), "expected id, got: {body:?}");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn create_workspace_rejects_unauthenticated(pool: PgPool) {
    let (app, _state) = app_and_state(pool).await;
    let (status, _) = send(
        &app,
        "POST",
        "/api/v1/workspaces",
        None,
        Some(json!({ "name": "Nope WS" })),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn create_workspace_rejects_blank_name(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (_, _, token) = seed_and_login(&app, &state, "ws-blank", true).await;

    let (status, _) = send(
        &app,
        "POST",
        "/api/v1/workspaces",
        Some(&token),
        Some(json!({ "name": "" })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn get_workspace_owner_ok_nonmember_forbidden(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "ws-get-owner", false).await;
    let (_, _, outsider_token) = seed_and_login(&app, &state, "ws-get-out", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Get WS").await;

    let (status, _) = send(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{ws_id}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, body) = send(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{ws_id}"),
        Some(&owner_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["id"], ws_id.to_string());

    let (status, _) = send(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{ws_id}"),
        Some(&outsider_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn update_workspace_admin_ok_member_and_nonmember_forbidden(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "ws-upd-owner", false).await;
    let (member_id, _, member_token) = seed_and_login(&app, &state, "ws-upd-mem", false).await;
    let (_, _, outsider_token) = seed_and_login(&app, &state, "ws-upd-out", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Update WS").await;
    add_ws_member(&state, ws_id, member_id, "member").await;

    let body = json!({ "description": "updated desc" });

    let (status, _) = send(
        &app,
        "PATCH",
        &format!("/api/v1/workspaces/{ws_id}"),
        None,
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, resp) = send(
        &app,
        "PATCH",
        &format!("/api/v1/workspaces/{ws_id}"),
        Some(&owner_token),
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "owner update: {resp:?}");

    let (status, _) = send(
        &app,
        "PATCH",
        &format!("/api/v1/workspaces/{ws_id}"),
        Some(&member_token),
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _) = send(
        &app,
        "PATCH",
        &format!("/api/v1/workspaces/{ws_id}"),
        Some(&outsider_token),
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn delete_and_restore_workspace_admin_ok_nonadmin_forbidden(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "ws-del-owner", false).await;
    let (member_id, _, member_token) = seed_and_login(&app, &state, "ws-del-mem", false).await;
    let (_, _, outsider_token) = seed_and_login(&app, &state, "ws-del-out", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Delete WS").await;
    add_ws_member(&state, ws_id, member_id, "member").await;

    let (status, _) = send(
        &app,
        "DELETE",
        &format!("/api/v1/workspaces/{ws_id}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _) = send(
        &app,
        "DELETE",
        &format!("/api/v1/workspaces/{ws_id}"),
        Some(&member_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _) = send(
        &app,
        "DELETE",
        &format!("/api/v1/workspaces/{ws_id}"),
        Some(&outsider_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, body) = send(
        &app,
        "DELETE",
        &format!("/api/v1/workspaces/{ws_id}"),
        Some(&owner_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "owner soft delete: {body:?}");

    let (status, body) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/restore"),
        Some(&owner_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "owner restore: {body:?}");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn restore_workspace_rejects_unauthenticated(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "ws-restore", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Restore WS").await;

    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/restore"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn list_deleted_workspaces_requires_auth(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (_, _, token) = seed_and_login(&app, &state, "ws-deleted", false).await;

    let (status, _) = send(&app, "GET", "/api/v1/workspaces/deleted", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, body) = send(
        &app,
        "GET",
        "/api/v1/workspaces/deleted",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body["data"].is_array(),
        "expected data array, got: {body:?}"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn list_members_member_ok_nonmember_forbidden(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "mem-list-owner", false).await;
    let (_, _, outsider_token) = seed_and_login(&app, &state, "mem-list-out", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Members WS").await;

    let (status, _) = send(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{ws_id}/members"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, body) = send(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{ws_id}/members"),
        Some(&owner_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body["data"].is_array(),
        "expected data array, got: {body:?}"
    );

    let (status, _) = send(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{ws_id}/members"),
        Some(&outsider_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

async fn listed(
    app: &axum::Router,
    token: &str,
    ws_id: uuid::Uuid,
    query: &str,
) -> Vec<(String, bool)> {
    let (status, body) = send(
        app,
        "GET",
        &format!("/api/v1/workspaces/{ws_id}/members{query}"),
        Some(token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    body["data"]
        .as_array()
        .expect("array")
        .iter()
        .map(|m| {
            (
                m["user_id"].as_str().expect("user id").to_string(),
                m["deactivated"].as_bool().expect("deactivated"),
            )
        })
        .collect()
}

#[test_macros::db_test(migrations = "../migrations")]
async fn erased_and_suspended_accounts_stay_out_of_the_member_list_unless_asked_for(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner) = seed_and_login(&app, &state, "deact-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Deactivated WS").await;
    let ch = seed_channel(&state, ws_id, owner_id, "shared", false).await;
    let (erased_id, _) = seed(&state, "deact-erased", false).await;
    let (suspended_id, _) = seed(&state, "deact-suspended", false).await;
    let (active_id, _) = seed(&state, "deact-active", false).await;
    let (guest_id, _, guest) = seed_and_login(&app, &state, "deact-guest", false).await;
    for (user, role) in [
        (erased_id, "member"),
        (suspended_id, "member"),
        (active_id, "member"),
        (guest_id, "guest"),
    ] {
        add_ws_member(&state, ws_id, user, role).await;
        state
            .workspace_service
            .repo()
            .add_channel_member(ch, user, &crate::workspace::models::ChannelRole::Member)
            .await
            .expect("join");
    }

    let (_, _, instance_admin) = seed_and_login(&app, &state, "deact-admin", true).await;
    let (status, body) = send(
        &app,
        "DELETE",
        &format!("/api/v1/admin/users/{erased_id}/data"),
        Some(&instance_admin),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    let (status, body) = send(
        &app,
        "POST",
        &format!("/api/v1/admin/users/{suspended_id}/suspend"),
        Some(&instance_admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");

    let erased = (erased_id.to_string(), true);
    let suspended = (suspended_id.to_string(), true);
    let active = (active_id.to_string(), false);

    for token in [&owner, &guest] {
        let members = listed(&app, token, ws_id, "").await;
        assert!(members.contains(&active), "{members:?}");
        assert!(
            members.iter().all(|(_, deactivated)| !deactivated),
            "nobody who can no longer sign in is listed: {members:?}"
        );

        let found = listed(&app, token, ws_id, "?q=deleted").await;
        assert!(found.is_empty(), "the directory search: {found:?}");

        let everyone = listed(&app, token, ws_id, "?include_deactivated=true").await;
        for person in [&erased, &suspended, &active] {
            assert!(
                everyone.contains(person),
                "{person:?} is named for their old messages: {everyone:?}"
            );
        }
    }

    let found = listed(&app, &owner, ws_id, "?q=deleted&include_deactivated=true").await;
    assert_eq!(
        found,
        vec![erased],
        "asked for, the erased account is found"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn update_member_role_admin_only(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "role-owner", false).await;
    let (member_id, _, member_token) = seed_and_login(&app, &state, "role-mem", false).await;
    let (target_id, _, _) = seed_and_login(&app, &state, "role-target", false).await;
    let (_, _, outsider_token) = seed_and_login(&app, &state, "role-out", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Role WS").await;
    add_ws_member(&state, ws_id, member_id, "member").await;
    add_ws_member(&state, ws_id, target_id, "member").await;

    let path = format!("/api/v1/workspaces/{ws_id}/members/{target_id}/role");
    let body = json!({ "role": "admin" });

    let (status, _) = send(&app, "PATCH", &path, None, Some(body.clone())).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _) = send(
        &app,
        "PATCH",
        &path,
        Some(&member_token),
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _) = send(
        &app,
        "PATCH",
        &path,
        Some(&outsider_token),
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, resp) = send(&app, "PATCH", &path, Some(&owner_token), Some(body)).await;
    assert_eq!(status, StatusCode::OK, "owner role update: {resp:?}");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn remove_member_admin_only(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "rm-owner", false).await;
    let (member_id, _, member_token) = seed_and_login(&app, &state, "rm-mem", false).await;
    let (target_id, _, _) = seed_and_login(&app, &state, "rm-target", false).await;
    let (_, _, outsider_token) = seed_and_login(&app, &state, "rm-out", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Remove WS").await;
    add_ws_member(&state, ws_id, member_id, "member").await;
    add_ws_member(&state, ws_id, target_id, "member").await;

    let path = format!("/api/v1/workspaces/{ws_id}/members/{target_id}");

    let (status, _) = send(&app, "DELETE", &path, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _) = send(&app, "DELETE", &path, Some(&member_token), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _) = send(&app, "DELETE", &path, Some(&outsider_token), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, resp) = send(&app, "DELETE", &path, Some(&owner_token), None).await;
    assert_eq!(status, StatusCode::OK, "owner remove member: {resp:?}");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn list_invites_admin_only(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "inv-list-owner", false).await;
    let (member_id, _, member_token) = seed_and_login(&app, &state, "inv-list-mem", false).await;
    let (_, _, outsider_token) = seed_and_login(&app, &state, "inv-list-out", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Invite List WS").await;
    add_ws_member(&state, ws_id, member_id, "member").await;

    let path = format!("/api/v1/workspaces/{ws_id}/invites");

    let (status, _) = send(&app, "GET", &path, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _) = send(&app, "GET", &path, Some(&member_token), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _) = send(&app, "GET", &path, Some(&outsider_token), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, body) = send(&app, "GET", &path, Some(&owner_token), None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body["data"].is_array(),
        "expected data array, got: {body:?}"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn create_invite_admin_only(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "inv-new-owner", false).await;
    let (member_id, _, member_token) = seed_and_login(&app, &state, "inv-new-mem", false).await;
    let (_, _, outsider_token) = seed_and_login(&app, &state, "inv-new-out", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Invite Create WS").await;
    add_ws_member(&state, ws_id, member_id, "member").await;

    let path = format!("/api/v1/workspaces/{ws_id}/invites");
    let body = json!({ "role": "member", "max_uses": 5 });

    let (status, _) = send(&app, "POST", &path, None, Some(body.clone())).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _) = send(&app, "POST", &path, Some(&member_token), Some(body.clone())).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _) = send(
        &app,
        "POST",
        &path,
        Some(&outsider_token),
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, resp) = send(&app, "POST", &path, Some(&owner_token), Some(body)).await;
    assert_eq!(status, StatusCode::OK, "owner create invite: {resp:?}");
    assert!(
        resp["token"].is_string(),
        "expected invite token, got: {resp:?}"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn accept_invite_bogus_token_is_404_and_valid_token_joins(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "inv-acc-owner", false).await;
    let (joiner_id, _, joiner_token) = seed_and_login(&app, &state, "inv-acc-join", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Accept WS").await;

    let (status, _) = send(&app, "POST", "/api/v1/invites/whatever/accept", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _) = send(
        &app,
        "POST",
        "/api/v1/invites/this-token-does-not-exist/accept",
        Some(&joiner_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, invite) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/invites"),
        Some(&owner_token),
        Some(json!({ "role": "member", "max_uses": 5 })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "create invite: {invite:?}");
    let token = invite["token"].as_str().expect("invite token");

    let (status, resp) = send(
        &app,
        "POST",
        &format!("/api/v1/invites/{token}/accept"),
        Some(&joiner_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "accept invite: {resp:?}");

    let joined: Vec<serde_json::Value> = sqlx::query_scalar(
        "SELECT payload FROM event_outbox WHERE event_type = 'workspace.member_joined' AND workspace_id = $1",
    )
    .bind(ws_id)
    .fetch_all(&state.pool)
    .await
    .unwrap();
    assert_eq!(
        joined,
        vec![json!({ "workspace_id": ws_id, "user_id": joiner_id })],
        "joining is announced, so the new member's other apps show the workspace"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn revoke_invite_admin_only(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "inv-rev-owner", false).await;
    let (member_id, _, member_token) = seed_and_login(&app, &state, "inv-rev-mem", false).await;
    let (_, _, outsider_token) = seed_and_login(&app, &state, "inv-rev-out", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Revoke WS").await;
    add_ws_member(&state, ws_id, member_id, "member").await;

    let (status, invite) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/invites"),
        Some(&owner_token),
        Some(json!({ "role": "member", "max_uses": 5 })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "create invite: {invite:?}");
    let invite_id = invite["id"].as_str().expect("invite id");
    let path = format!("/api/v1/workspaces/{ws_id}/invites/{invite_id}");

    let (status, _) = send(&app, "DELETE", &path, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _) = send(&app, "DELETE", &path, Some(&member_token), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _) = send(&app, "DELETE", &path, Some(&outsider_token), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, resp) = send(&app, "DELETE", &path, Some(&owner_token), None).await;
    assert_eq!(status, StatusCode::OK, "owner revoke invite: {resp:?}");
}

fn uuid_suffix() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

#[test_macros::db_test(migrations = "../migrations")]
async fn workspace_admin_cannot_outrank_owner_or_itself(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "esc-owner", false).await;
    let (admin_id, _, admin_token) = seed_and_login(&app, &state, "esc-admin", false).await;
    let (member_id, _, _) = seed_and_login(&app, &state, "esc-member", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Escalation WS").await;
    add_ws_member(&state, ws_id, admin_id, "admin").await;
    add_ws_member(&state, ws_id, member_id, "member").await;

    let (status, body) = send(
        &app,
        "PATCH",
        &format!("/api/v1/workspaces/{ws_id}/members/{admin_id}/role"),
        Some(&admin_token),
        Some(json!({ "role": "owner" })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "self promotion: {body:?}");

    let (status, body) = send(
        &app,
        "PATCH",
        &format!("/api/v1/workspaces/{ws_id}/members/{owner_id}/role"),
        Some(&admin_token),
        Some(json!({ "role": "member", "max_uses": 5 })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "owner demotion: {body:?}");

    let (status, body) = send(
        &app,
        "PATCH",
        &format!("/api/v1/workspaces/{ws_id}/members/{member_id}/role"),
        Some(&admin_token),
        Some(json!({ "role": "owner" })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "granting owner: {body:?}");

    let (status, body) = send(
        &app,
        "DELETE",
        &format!("/api/v1/workspaces/{ws_id}/members/{owner_id}"),
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "removing owner: {body:?}");

    let (status, body) = send(
        &app,
        "PATCH",
        &format!("/api/v1/workspaces/{ws_id}/members/{member_id}/role"),
        Some(&admin_token),
        Some(json!({ "role": "admin" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "admin promoting a member: {body:?}");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn deleting_a_workspace_is_owner_only(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "del-owner", false).await;
    let (admin_id, _, admin_token) = seed_and_login(&app, &state, "del-admin", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Delete WS").await;
    add_ws_member(&state, ws_id, admin_id, "admin").await;

    let path = format!("/api/v1/workspaces/{ws_id}");
    let (status, body) = send(&app, "DELETE", &path, Some(&admin_token), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "admin delete: {body:?}");

    let (status, body) = send(&app, "DELETE", &path, Some(&owner_token), None).await;
    assert_eq!(status, StatusCode::OK, "owner delete: {body:?}");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn guests_cannot_create_channels_or_reach_public_ones(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "guest-owner", false).await;
    let (guest_id, _, guest_token) = seed_and_login(&app, &state, "guest-user", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Guest WS").await;
    add_ws_member(&state, ws_id, guest_id, "guest").await;
    let public_ch = seed_channel(&state, ws_id, owner_id, "public-room", false).await;

    let (status, body) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/channels"),
        Some(&guest_token),
        Some(json!({ "name": "guest-room" })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "guest create channel: {body:?}"
    );

    let (status, body) = send(
        &app,
        "GET",
        &format!("/api/v1/channels/{public_ch}/messages"),
        Some(&guest_token),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "guest reads public: {body:?}"
    );

    let (status, body) = send(
        &app,
        "POST",
        &format!("/api/v1/channels/{public_ch}/members"),
        Some(&owner_token),
        Some(json!({ "user_id": guest_id })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "adding guest to channel: {body:?}");

    let (status, body) = send(
        &app,
        "POST",
        &format!("/api/v1/channels/{public_ch}/members"),
        Some(&owner_token),
        Some(json!({ "user_id": guest_id })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "re-adding an existing member: {body:?}"
    );

    let (status, body) = send(
        &app,
        "GET",
        &format!("/api/v1/channels/{public_ch}/messages"),
        Some(&guest_token),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "guest reads joined channel: {body:?}"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn link_invite_requires_an_explicit_use_limit(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "inv-cap-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Invite Cap WS").await;
    let path = format!("/api/v1/workspaces/{ws_id}/invites");

    let (status, body) = send(
        &app,
        "POST",
        &path,
        Some(&owner_token),
        Some(json!({ "role": "member" })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "a link invite with no max_uses must be refused: {body:?}"
    );

    let (status, body) = send(
        &app,
        "POST",
        &path,
        Some(&owner_token),
        Some(json!({ "role": "member", "max_uses": 1000 })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "over the cap: {body:?}"
    );

    let (status, body) = send(
        &app,
        "POST",
        &path,
        Some(&owner_token),
        Some(json!({ "role": "member", "max_uses": 5, "expires_in_hours": 1000 })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "over the max lifetime: {body:?}"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn every_new_invite_carries_an_expiry_and_a_use_limit(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "inv-bounded-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Invite Bounded WS").await;

    let (status, invite) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/invites"),
        Some(&owner_token),
        Some(json!({ "role": "member", "max_uses": 3 })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "create invite: {invite:?}");
    assert_eq!(invite["max_uses"], 3);
    assert!(
        invite["expires_at"].is_string(),
        "an invite without an expiry is a permanent key: {invite:?}"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn an_email_invite_only_works_for_the_address_it_was_issued_to(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "inv-bind-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Invite Bind WS").await;

    let invited_email = unique_email("inv-bind-invited");
    let (status, invite) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/invites"),
        Some(&owner_token),
        Some(json!({ "role": "member", "email": invited_email })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "create invite: {invite:?}");
    assert_eq!(invite["max_uses"], 1, "an email invite is for one person");
    let token = invite["token"].as_str().expect("invite token").to_string();

    let (_, _, wrong_token) = seed_and_login(&app, &state, "inv-bind-wrong", false).await;
    let (status, body) = send(
        &app,
        "POST",
        &format!("/api/v1/invites/{token}/accept"),
        Some(&wrong_token),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "a forwarded invite must not let a different account in: {body:?}"
    );

    let hash = crate::auth::service::AuthService::hash_password(PASSWORD)
        .await
        .expect("hash");
    state
        .auth_service
        .repo()
        .activate(
            state
                .auth_service
                .repo()
                .find_by_email(&invited_email)
                .await
                .expect("find invited")
                .expect("invited user was provisioned")
                .id,
            &hash,
            "Invited",
        )
        .await
        .expect("activate invited");
    let invited_token = login(&app, &invited_email, PASSWORD).await;

    let (status, body) = send(
        &app,
        "POST",
        &format!("/api/v1/invites/{token}/accept"),
        Some(&invited_token),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the invited address joins: {body:?}"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn an_expired_invite_is_refused(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "inv-exp-owner", false).await;
    let (_, _, joiner_token) = seed_and_login(&app, &state, "inv-exp-joiner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Invite Expiry WS").await;

    let (_, invite) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/invites"),
        Some(&owner_token),
        Some(json!({ "role": "member", "max_uses": 5 })),
    )
    .await;
    let token = invite["token"].as_str().expect("invite token").to_string();

    sqlx::query(
        "UPDATE workspace_invites SET expires_at = NOW() - INTERVAL '1 hour' WHERE token = $1",
    )
    .bind(&token)
    .execute(&state.pool)
    .await
    .expect("expire the invite");

    let (status, body) = send(
        &app,
        "POST",
        &format!("/api/v1/invites/{token}/accept"),
        Some(&joiner_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "expired invite: {body:?}");
}

/// A guest is somebody from outside who was let into a room. Every other guest
/// rule in the product holds them to the channels they were added to; the
/// directory was the one door still open, and it was the one handing over a
/// staff list with addresses.
#[sqlx::test(migrations = "../migrations")]
async fn a_guest_sees_only_the_people_they_share_a_channel_with(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, owner_email, _owner_token) =
        seed_and_login(&app, &state, "dir-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Directory").await;

    let (shared_id, shared_email, _) = seed_and_login(&app, &state, "dir-shared", false).await;
    add_ws_member(&state, ws_id, shared_id, "member").await;
    let (unrelated_id, unrelated_email, _) =
        seed_and_login(&app, &state, "dir-unrelated", false).await;
    add_ws_member(&state, ws_id, unrelated_id, "member").await;

    let (guest_id, _, guest_token) = seed_and_login(&app, &state, "dir-guest", false).await;
    add_ws_member(&state, ws_id, guest_id, "guest").await;

    let shared_channel = seed_channel(&state, ws_id, owner_id, "shared-room", true).await;
    for member in [shared_id, guest_id] {
        state
            .workspace_service
            .repo()
            .add_channel_member(
                shared_channel,
                member,
                &crate::workspace::models::ChannelRole::Member,
            )
            .await
            .expect("add to the shared channel");
    }

    let (status, body) = send(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{ws_id}/members"),
        Some(&guest_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");

    let seen: Vec<&str> = body["data"]
        .as_array()
        .expect("data")
        .iter()
        .filter_map(|m| m["user_id"].as_str())
        .collect();
    assert!(
        seen.contains(&guest_id.to_string().as_str()),
        "a guest sees themselves"
    );
    assert!(
        seen.contains(&shared_id.to_string().as_str()),
        "and the person in their channel"
    );
    assert!(
        !seen.contains(&unrelated_id.to_string().as_str()),
        "but not somebody they share nothing with: {body:?}"
    );
    assert!(
        seen.contains(&owner_id.to_string().as_str()),
        "the owner created the channel and is in it, so they are visible for the same reason"
    );

    let payload = serde_json::to_string(&body).expect("serialize");
    for email in [&shared_email, &unrelated_email, &owner_email] {
        assert!(
            !payload.contains(email.as_str()),
            "a guest gets no addresses at all, not even for people they can see"
        );
    }
}

#[sqlx::test(migrations = "../migrations")]
async fn an_ordinary_member_still_sees_the_whole_workspace(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, owner_email, _) = seed_and_login(&app, &state, "dir-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Directory").await;
    let (member_id, _, member_token) = seed_and_login(&app, &state, "dir-member", false).await;
    add_ws_member(&state, ws_id, member_id, "member").await;

    let (status, body) = send(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{ws_id}/members"),
        Some(&member_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"].as_array().expect("data").len(), 2);
    assert!(
        serde_json::to_string(&body)
            .expect("serialize")
            .contains(owner_email.as_str()),
        "the workspace already trusts a member with its own directory"
    );
}

#[sqlx::test(migrations = "../migrations")]
async fn a_guest_in_no_channels_sees_only_themselves(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "dir-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Directory").await;
    let (guest_id, _, guest_token) = seed_and_login(&app, &state, "dir-guest", false).await;
    add_ws_member(&state, ws_id, guest_id, "guest").await;

    let (status, body) = send(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{ws_id}/members"),
        Some(&guest_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let seen = body["data"].as_array().expect("data");
    assert_eq!(seen.len(), 1, "an empty list, not the workspace: {body:?}");
    assert_eq!(
        seen[0]["user_id"].as_str(),
        Some(guest_id.to_string().as_str())
    );
}

/// A workspace picks its face the way a person picks theirs, and the remove
/// button has to actually remove: `COALESCE` alone could only ever set one.
#[sqlx::test(migrations = "../migrations")]
async fn a_workspace_icon_can_be_set_and_taken_off(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "icon-owner", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Faces").await;

    let (status, body) = send(
        &app,
        "PATCH",
        &format!("/api/v1/workspaces/{ws_id}"),
        Some(&token),
        Some(serde_json::json!({ "icon_url": "/api/v1/files/download/emoji/logo.png" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    assert_eq!(body["icon_url"], "/api/v1/files/download/emoji/logo.png");

    let (status, unchanged) = send(
        &app,
        "PATCH",
        &format!("/api/v1/workspaces/{ws_id}"),
        Some(&token),
        Some(serde_json::json!({ "name": "Faces renamed" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        unchanged["icon_url"], "/api/v1/files/download/emoji/logo.png",
        "leaving the field out leaves the icon alone"
    );

    let (status, cleared) = send(
        &app,
        "PATCH",
        &format!("/api/v1/workspaces/{ws_id}"),
        Some(&token),
        Some(serde_json::json!({ "icon_url": "" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        cleared["icon_url"].is_null(),
        "an empty string takes it off"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn registration_token_accept_joins_an_already_active_account(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "reg-acc-owner", false).await;
    let (joiner_id, joiner_email, joiner_token) =
        seed_and_login(&app, &state, "reg-acc-join", false).await;
    let (_, _, other_token) = seed_and_login(&app, &state, "reg-acc-other", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Second WS").await;

    let (_, reg_token) = email_invite(
        &state,
        ws_id,
        owner_id,
        joiner_id,
        &joiner_email,
        crate::workspace::models::WorkspaceRole::Member,
    )
    .await;

    let (status, resp) = send(
        &app,
        "GET",
        &format!("/api/v1/auth/invites/{reg_token}/verify"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "verify invite: {resp:?}");
    assert_eq!(
        resp["already_registered"], true,
        "an active account must be flagged so the page offers a join, not a signup: {resp:?}"
    );

    let path = format!("/api/v1/auth/invites/{reg_token}/accept");

    let (status, _) = send(&app, "POST", &path, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _) = send(&app, "POST", &path, Some(&other_token), None).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "an invite may only be accepted by the account it was issued to"
    );

    let (status, resp) = send(&app, "POST", &path, Some(&joiner_token), None).await;
    assert_eq!(status, StatusCode::OK, "accept invite: {resp:?}");
    assert_eq!(resp["workspace_id"], ws_id.to_string());

    let (status, resp) = send(&app, "GET", "/api/v1/workspaces", Some(&joiner_token), None).await;
    assert_eq!(status, StatusCode::OK);
    let joined = resp["data"]
        .as_array()
        .expect("workspace list")
        .iter()
        .any(|ws| ws["id"] == ws_id.to_string());
    assert!(
        joined,
        "invited workspace must appear for the joiner: {resp:?}"
    );

    let (status, resp) = send(&app, "POST", &path, Some(&joiner_token), None).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "accepting twice must be a no-op, not an error: {resp:?}"
    );
}

async fn outbound_to(state: &crate::state::AppState, email: &str) -> Vec<(String, String)> {
    sqlx::query_as(
        "SELECT subject, text_body FROM outbound_emails WHERE to_address = $1 ORDER BY created_at",
    )
    .bind(email)
    .fetch_all(&state.pool)
    .await
    .expect("outbound emails")
}

#[test_macros::db_test(migrations = "../migrations")]
async fn an_instance_without_email_still_invites_by_link(pool: PgPool) {
    let config = crate::config::AppConfig {
        smtp_host: String::new(),
        ..test_config()
    };
    let (app, state) = app_and_state_with(pool, config).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "inv-nosmtp", false).await;
    let ws_id = seed_workspace(&state, owner_id, "No Mail WS").await;
    let invitee = format!("newcomer-{}@test.local", uuid::Uuid::new_v4().simple());

    let (status, created) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/invites"),
        Some(&owner_token),
        Some(json!({ "email": invitee, "role": "member" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created:?}");
    assert_eq!(
        created["email_status"], "not_configured",
        "nothing claims an email went out"
    );
    assert!(outbound_to(&state, &invitee).await.is_empty());

    let url = created["invite_url"].as_str().expect("invite url");
    let token = url.rsplit('/').next().expect("token");
    let (status, preview) = send(
        &app,
        "GET",
        &format!("/api/v1/auth/invites/{token}/verify"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the copied link opens: {preview:?}");
    assert_eq!(preview["email"], invitee);

    let (status, body) = send(
        &app,
        "POST",
        "/api/v1/auth/complete-registration",
        None,
        Some(json!({ "token": token, "password": "longenough123", "display_name": "Newcomer" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    let joined: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM workspace_members m JOIN users u ON u.id = m.user_id WHERE m.workspace_id = $1 AND u.email = $2)",
    )
    .bind(ws_id)
    .bind(&invitee)
    .fetch_one(&state.pool)
    .await
    .expect("membership");
    assert!(joined, "the link alone gets them in");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn an_invite_whose_email_could_not_go_says_so(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "inv-fail", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Failing Mail WS").await;
    sqlx::raw_sql(
        "CREATE FUNCTION refuse_mail() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'mail is down'; END $$;
         CREATE TRIGGER refuse_mail BEFORE INSERT ON outbound_emails FOR EACH ROW EXECUTE FUNCTION refuse_mail();",
    )
    .execute(&state.pool)
    .await
    .expect("break the outbox");

    let (status, created) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/invites"),
        Some(&owner_token),
        Some(json!({ "email": format!("unlucky-{}@test.local", uuid::Uuid::new_v4().simple()) })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created:?}");
    assert_eq!(created["email_status"], "failed");
    assert!(created["invite_url"].is_string(), "the link still works");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_pending_invite_hands_out_its_link_to_admins_until_revoked(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "inv-link-owner", false).await;
    let (member_id, _, member_token) = seed_and_login(&app, &state, "inv-link-mem", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Link WS").await;
    add_ws_member(&state, ws_id, member_id, "member").await;
    let invitee = format!("later-{}@test.local", uuid::Uuid::new_v4().simple());

    let (_, created) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/invites"),
        Some(&owner_token),
        Some(json!({ "email": invitee })),
    )
    .await;
    assert_eq!(created["email_status"], "sent");
    let invite_id = created["id"].as_str().expect("id").to_string();
    let link = format!("/api/v1/workspaces/{ws_id}/invites/{invite_id}/link");

    let (status, _) = send(&app, "GET", &link, Some(&member_token), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = send(&app, "GET", &link, Some(&owner_token), None).await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    let token = body["url"]
        .as_str()
        .expect("url")
        .rsplit('/')
        .next()
        .expect("token")
        .to_string();
    let (status, _) = send(
        &app,
        "GET",
        &format!("/api/v1/auth/invites/{token}/verify"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _) = send(
        &app,
        "DELETE",
        &format!("/api/v1/workspaces/{ws_id}/invites/{invite_id}"),
        Some(&owner_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = send(&app, "GET", &link, Some(&owner_token), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = send(
        &app,
        "GET",
        &format!("/api/v1/auth/invites/{token}/verify"),
        None,
        None,
    )
    .await;
    assert_ne!(status, StatusCode::OK, "a copied link dies with its invite");
}

async fn restrict_creation(app: &axum::Router, admin: &str, on: bool) {
    let (status, settings) = send(
        app,
        "PATCH",
        "/api/v1/admin/settings",
        Some(admin),
        Some(json!({ "workspace_creation_restricted": on })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{settings:?}");
    assert_eq!(settings["workspace_creation_restricted"], on);
}

async fn create(app: &axum::Router, token: &str) -> (StatusCode, serde_json::Value) {
    send(
        app,
        "POST",
        "/api/v1/workspaces",
        Some(token),
        Some(json!({ "name": format!("Team {}", uuid_suffix()) })),
    )
    .await
}

async fn set_role(app: &axum::Router, admin: &str, user_id: uuid::Uuid, role: &str) {
    let (status, body) = send(
        app,
        "PATCH",
        &format!("/api/v1/admin/users/{user_id}/instance-role"),
        Some(admin),
        Some(json!({ "role": role })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    assert_eq!(body["role"], role);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn only_creators_and_admins_create_a_workspace_until_an_admin_opens_it_to_everyone(
    pool: PgPool,
) {
    let (app, state) = app_and_state(pool).await;
    let (_, _, admin) = seed_and_login(&app, &state, "restrict-admin", true).await;
    let (_, _, member) = seed_and_login(&app, &state, "restrict-member", false).await;

    let (_, info) = send(&app, "GET", "/api/v1/instance/info", None, None).await;
    assert_eq!(info["workspace_creation_restricted"], true);

    let before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM workspaces")
        .fetch_one(&state.pool)
        .await
        .expect("count");
    let (status, body) = create(&app, &member).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body:?}");
    let after: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM workspaces")
        .fetch_one(&state.pool)
        .await
        .expect("count");
    assert_eq!(before, after, "a refused member leaves no workspace behind");

    let (status, body) = create(&app, &admin).await;
    assert_eq!(status, StatusCode::OK, "an instance admin can: {body:?}");

    restrict_creation(&app, &admin, false).await;
    let (_, info) = send(&app, "GET", "/api/v1/instance/info", None, None).await;
    assert_eq!(info["workspace_creation_restricted"], false);
    let (status, body) = create(&app, &member).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "opening it to everyone lets members: {body:?}"
    );

    restrict_creation(&app, &admin, true).await;
    let (status, body) = create(&app, &member).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "and closing it again stops them: {body:?}"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_workspace_creator_creates_without_being_an_admin(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (_, _, admin) = seed_and_login(&app, &state, "creator-admin", true).await;
    let (creator_id, _, creator) = seed_and_login(&app, &state, "creator-user", false).await;

    let (status, _) = create(&app, &creator).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    set_role(&app, &admin, creator_id, "workspace_creator").await;
    let (_, me) = send(&app, "GET", "/api/v1/users/me", Some(&creator), None).await;
    assert_eq!(me["instance_role"], "workspace_creator");
    let (_, users) = send(&app, "GET", "/api/v1/admin/users", Some(&admin), None).await;
    let listed = users["data"]
        .as_array()
        .expect("users")
        .iter()
        .find(|u| u["id"] == creator_id.to_string())
        .expect("the creator is listed");
    assert_eq!(listed["instance_role"], "workspace_creator");

    let (status, body) = create(&app, &creator).await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    let (status, _) = send(&app, "GET", "/api/v1/admin/users", Some(&creator), None).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "creating workspaces opens nothing of the admin panel"
    );

    set_role(&app, &admin, creator_id, "member").await;
    let (status, _) = create(&app, &creator).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "taking the role back takes the right"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn an_admin_role_replaces_the_creator_role(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (_, _, admin) = seed_and_login(&app, &state, "ladder-admin", true).await;
    let (user_id, _) = seed(&state, "ladder-user", false).await;

    set_role(&app, &admin, user_id, "workspace_creator").await;
    set_role(&app, &admin, user_id, "admin").await;
    let (admin_flag, creator_flag): (bool, bool) =
        sqlx::query_as("SELECT is_instance_admin, workspace_creator FROM users WHERE id = $1")
            .bind(user_id)
            .fetch_one(&state.pool)
            .await
            .expect("user");
    assert!(admin_flag && !creator_flag, "one role at a time");

    let (status, _) = send(
        &app,
        "PATCH",
        &format!("/api/v1/admin/users/{}/instance-role", uuid::Uuid::new_v4()),
        Some(&admin),
        Some(json!({ "role": "admin" })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = send(
        &app,
        "PATCH",
        &format!("/api/v1/admin/users/{user_id}/instance-role"),
        Some(&admin),
        Some(json!({ "role": "owner" })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_settings_change_touches_only_the_setting_it_names(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (_, _, admin) = seed_and_login(&app, &state, "settings-partial", true).await;

    restrict_creation(&app, &admin, false).await;
    let (_, settings) = send(&app, "GET", "/api/v1/admin/settings", Some(&admin), None).await;
    assert_eq!(settings["email_code_sign_in"], true);
    assert_eq!(settings["workspace_creation_restricted"], false);

    let (status, settings) = send(
        &app,
        "PATCH",
        "/api/v1/admin/settings",
        Some(&admin),
        Some(json!({ "email_code_sign_in": false })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(settings["email_code_sign_in"], false);
    assert_eq!(settings["workspace_creation_restricted"], false);

    let (status, _) = send(
        &app,
        "PATCH",
        "/api/v1/admin/settings",
        Some(&admin),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    let (_, _, member) = seed_and_login(&app, &state, "settings-member", false).await;
    let (status, _) = send(
        &app,
        "PATCH",
        "/api/v1/admin/settings",
        Some(&member),
        Some(json!({ "workspace_creation_restricted": true })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

async fn post(app: &axum::Router, token: &str, channel: uuid::Uuid, content: &str) {
    let (status, body) = send(
        app,
        "POST",
        &format!("/api/v1/channels/{channel}/messages"),
        Some(token),
        Some(json!({ "content": content })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
}

async fn join(state: &crate::state::AppState, channel: uuid::Uuid, user_id: uuid::Uuid) {
    state
        .workspace_service
        .repo()
        .add_channel_member(
            channel,
            user_id,
            &crate::workspace::models::ChannelRole::Member,
        )
        .await
        .expect("join channel");
}

async fn former(app: &axum::Router, token: &str, ws_id: uuid::Uuid) -> serde_json::Value {
    let (status, body) = send(
        app,
        "GET",
        &format!("/api/v1/workspaces/{ws_id}/former-members"),
        Some(token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    body["data"].clone()
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_member_who_left_keeps_the_name_they_had_here(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner) = seed_and_login(&app, &state, "former-owner", false).await;
    let (lena_id, _, lena) = seed_and_login(&app, &state, "former-lena", false).await;
    let (_, _, outsider) = seed_and_login(&app, &state, "former-out", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Former WS").await;
    add_ws_member(&state, ws_id, lena_id, "member").await;
    let ch = seed_channel(&state, ws_id, owner_id, "handover", false).await;
    join(&state, ch, lena_id).await;

    let (status, body) = send(
        &app,
        "PATCH",
        &format!("/api/v1/workspaces/{ws_id}/profile"),
        Some(&lena),
        Some(json!({ "display_name": "Lena from Design" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    post(&app, &lena, ch, "handing this over").await;
    assert_eq!(former(&app, &owner, ws_id).await, json!([]));

    let (status, body) = send(
        &app,
        "DELETE",
        &format!("/api/v1/workspaces/{ws_id}/members/{lena_id}"),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");

    let (_, members) = send(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{ws_id}/members"),
        Some(&owner),
        None,
    )
    .await;
    assert!(
        members["data"]
            .as_array()
            .expect("members")
            .iter()
            .all(|m| m["user_id"] != lena_id.to_string()),
        "{members:?}"
    );
    assert_eq!(
        former(&app, &owner, ws_id).await,
        json!([{ "user_id": lena_id, "display_name": "Lena from Design", "avatar_url": null }])
    );

    let (status, _) = send(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{ws_id}/former-members"),
        Some(&outsider),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = send(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{ws_id}/former-members"),
        Some(&lena),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    add_ws_member(&state, ws_id, lena_id, "member").await;
    assert_eq!(former(&app, &owner, ws_id).await, json!([]));
}

#[test_macros::db_test(migrations = "../migrations")]
async fn someone_who_comes_back_gets_the_name_they_had_here(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner) = seed_and_login(&app, &state, "back-owner", false).await;
    let (lena_id, lena_email, lena) = seed_and_login(&app, &state, "back-lena", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Back WS").await;
    add_ws_member(&state, ws_id, lena_id, "member").await;
    let (status, body) = send(
        &app,
        "PATCH",
        &format!("/api/v1/workspaces/{ws_id}/profile"),
        Some(&lena),
        Some(json!({ "display_name": "Lena from Design" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    let (status, body) = send(
        &app,
        "DELETE",
        &format!("/api/v1/workspaces/{ws_id}/members/{lena_id}"),
        Some(&lena),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");

    let (_, token) = email_invite(
        &state,
        ws_id,
        owner_id,
        lena_id,
        &lena_email,
        crate::workspace::models::WorkspaceRole::Member,
    )
    .await;
    let (status, body) = send(
        &app,
        "POST",
        &format!("/api/v1/auth/invites/{token}/accept"),
        Some(&lena),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");

    assert_eq!(former(&app, &owner, ws_id).await, json!([]));
    let (_, members) = send(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{ws_id}/members"),
        Some(&owner),
        None,
    )
    .await;
    let back = members["data"]
        .as_array()
        .expect("members")
        .iter()
        .find(|m| m["user_id"] == lena_id.to_string())
        .expect("Lena is back")
        .clone();
    assert_eq!(back["display_name"], "Lena from Design", "{back:?}");
    let left: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM workspace_departures WHERE user_id = $1")
            .bind(lena_id)
            .fetch_one(&state.pool)
            .await
            .expect("departures");
    assert_eq!(left, 0);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_guest_sees_only_the_former_members_who_wrote_where_the_guest_is(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner) = seed_and_login(&app, &state, "former-g-owner", false).await;
    let (lena_id, _, lena) = seed_and_login(&app, &state, "former-g-lena", false).await;
    let (mark_id, _, mark) = seed_and_login(&app, &state, "former-g-mark", false).await;
    let (guest_id, _, guest) = seed_and_login(&app, &state, "former-g-guest", false).await;
    let ws_id = seed_workspace(&state, owner_id, "Guest Former WS").await;
    add_ws_member(&state, ws_id, lena_id, "member").await;
    add_ws_member(&state, ws_id, mark_id, "member").await;
    add_ws_member(&state, ws_id, guest_id, "guest").await;
    let shared = seed_channel(&state, ws_id, owner_id, "shared", false).await;
    let inner = seed_channel(&state, ws_id, owner_id, "inner", true).await;
    join(&state, shared, lena_id).await;
    join(&state, shared, guest_id).await;
    join(&state, inner, mark_id).await;
    post(&app, &lena, shared, "for the guest too").await;
    post(&app, &mark, inner, "staff only").await;

    for gone in [lena_id, mark_id] {
        let (status, body) = send(
            &app,
            "DELETE",
            &format!("/api/v1/workspaces/{ws_id}/members/{gone}"),
            Some(&owner),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body:?}");
    }

    let ids = |people: serde_json::Value| -> Vec<String> {
        people
            .as_array()
            .expect("former members")
            .iter()
            .map(|p| p["user_id"].as_str().expect("id").to_string())
            .collect()
    };
    let mut everyone = ids(former(&app, &owner, ws_id).await);
    everyone.sort();
    let mut expected = vec![lena_id.to_string(), mark_id.to_string()];
    expected.sort();
    assert_eq!(everyone, expected);
    assert_eq!(
        ids(former(&app, &guest, ws_id).await),
        vec![lena_id.to_string()]
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn an_erased_former_member_is_named_deleted_user(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner) = seed_and_login(&app, &state, "former-e-owner", false).await;
    let (lena_id, _, lena) = seed_and_login(&app, &state, "former-e-lena", false).await;
    let (_, _, admin) = seed_and_login(&app, &state, "former-e-admin", true).await;
    let ws_id = seed_workspace(&state, owner_id, "Erased Former WS").await;
    add_ws_member(&state, ws_id, lena_id, "member").await;
    let (status, body) = send(
        &app,
        "PATCH",
        &format!("/api/v1/workspaces/{ws_id}/profile"),
        Some(&lena),
        Some(json!({ "display_name": "Lena from Design" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    let (status, body) = send(
        &app,
        "DELETE",
        &format!("/api/v1/workspaces/{ws_id}/members/{lena_id}"),
        Some(&lena),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");

    let (status, body) = send(
        &app,
        "DELETE",
        &format!("/api/v1/admin/users/{lena_id}/data"),
        Some(&admin),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    assert_eq!(
        former(&app, &owner, ws_id).await,
        json!([{ "user_id": lena_id, "display_name": "Deleted user", "avatar_url": null }])
    );
}
