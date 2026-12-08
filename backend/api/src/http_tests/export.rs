use axum::http::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use super::common::*;

async fn run_pending_export(state: &crate::state::AppState) -> Uuid {
    let job = state
        .export_repo
        .claim_next()
        .await
        .expect("claim")
        .expect("a pending job");
    let id = job.id;
    // The worker's own body, called directly so the test does not race a poll.
    crate::export::job::run_for_test(state, job)
        .await
        .expect("export runs");
    id
}

async fn manifest_of(state: &crate::state::AppState, id: Uuid) -> serde_json::Value {
    state
        .export_repo
        .find(id)
        .await
        .expect("find")
        .expect("job")
        .manifest
        .expect("manifest")
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_workspace_export_counts_what_it_wrote(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner) = seed_and_login(&app, &state, "exp-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Export WS").await;
    let ch = seed_channel(&state, ws, owner_id, "main", false).await;

    for i in 0..3 {
        send(
            &app,
            "POST",
            &format!("/api/v1/channels/{ch}/messages"),
            Some(&owner),
            Some(json!({ "content": format!("line {i}") })),
        )
        .await;
    }

    let (status, body) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/exports"),
        Some(&owner),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");

    let id = run_pending_export(&state).await;
    let manifest = manifest_of(&state, id).await;

    let rows = manifest["files"]["messages.jsonl"]["rows"]
        .as_u64()
        .expect("row count");
    let actual: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM messages m JOIN channels c ON c.id = m.channel_id WHERE c.workspace_id = $1",
    )
    .bind(ws)
    .fetch_one(&state.pool)
    .await
    .expect("count");
    assert_eq!(
        rows, actual as u64,
        "the manifest counts what the database has"
    );

    let digest = manifest["files"]["messages.jsonl"]["sha256"]
        .as_str()
        .expect("digest");
    assert_eq!(digest.len(), 64, "and carries a checksum for it");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn private_conversations_stay_out_unless_asked_for(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner) = seed_and_login(&app, &state, "exp-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Export WS").await;
    let (other_id, _) = seed(&state, "exp-other", false).await;
    add_ws_member(&state, ws, other_id, "member").await;

    let (_, conv) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/conversations"),
        Some(&owner),
        Some(json!({ "participant_ids": [other_id] })),
    )
    .await;
    let conv_id = conv["id"].as_str().expect("id").to_string();
    send(
        &app,
        "POST",
        &format!("/api/v1/channels/{conv_id}/messages"),
        Some(&owner),
        Some(json!({ "content": "between us" })),
    )
    .await;

    send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/exports"),
        Some(&owner),
        Some(json!({})),
    )
    .await;
    let without = manifest_of(&state, run_pending_export(&state).await).await;
    assert_eq!(
        without["files"]["messages.jsonl"]["rows"], 0,
        "an owner clicking export does not sweep up everyone's DMs"
    );

    send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/exports"),
        Some(&owner),
        Some(json!({ "include_dms": true })),
    )
    .await;
    let with = manifest_of(&state, run_pending_export(&state).await).await;
    assert_eq!(with["files"]["messages.jsonl"]["rows"], 1);

    let opted_in: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_log WHERE action = 'export.requested' \
           AND (details->>'include_dms')::boolean = true",
    )
    .fetch_one(&state.pool)
    .await
    .expect("count");
    assert_eq!(opted_in, 1, "and opting in is itself on the record");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_user_export_contains_only_that_persons_authorship(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner) = seed_and_login(&app, &state, "exp-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Export WS").await;
    let ch = seed_channel(&state, ws, owner_id, "main", false).await;

    let (subject_id, subject_email) = seed(&state, "exp-subject", false).await;
    add_ws_member(&state, ws, subject_id, "member").await;
    let subject = login(&app, &subject_email, PASSWORD).await;

    send(
        &app,
        "POST",
        &format!("/api/v1/channels/{ch}/messages"),
        Some(&owner),
        Some(json!({ "content": "not theirs" })),
    )
    .await;
    send(
        &app,
        "POST",
        &format!("/api/v1/channels/{ch}/messages"),
        Some(&subject),
        Some(json!({ "content": "theirs" })),
    )
    .await;

    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/users/{subject_id}/exports"),
        Some(&subject),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "you may export your own data");

    let manifest = manifest_of(&state, run_pending_export(&state).await).await;
    assert_eq!(manifest["files"]["messages.jsonl"]["rows"], 1);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn exports_are_owner_only_and_downloads_work_once(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner) = seed_and_login(&app, &state, "exp-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Export WS").await;

    let (admin_id, admin_email) = seed(&state, "exp-admin", false).await;
    add_ws_member(&state, ws, admin_id, "admin").await;
    let admin = login(&app, &admin_email, PASSWORD).await;

    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/exports"),
        Some(&admin),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "an admin cannot export the whole workspace"
    );

    send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/exports"),
        Some(&owner),
        Some(json!({})),
    )
    .await;
    let id = run_pending_export(&state).await;

    let (status, body) = send(
        &app,
        "GET",
        &format!("/api/v1/exports/{id}"),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    let url = body["download_url"].as_str().expect("a download link");
    let token = url.rsplit('/').next().expect("token");

    let (status, _) = send(
        &app,
        "GET",
        &format!("/api/v1/exports/download/{token}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the link works");

    let (status, _) = send(
        &app,
        "GET",
        &format!("/api/v1/exports/download/{token}"),
        None,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "and only once — a pasted link is dead on arrival"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn anonymising_keeps_the_conversation_readable(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _owner) = seed_and_login(&app, &state, "exp-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Export WS").await;
    let ch = seed_channel(&state, ws, owner_id, "main", false).await;

    let (subject_id, subject_email) = seed(&state, "exp-subject", false).await;
    add_ws_member(&state, ws, subject_id, "member").await;
    let subject = login(&app, &subject_email, PASSWORD).await;
    send(
        &app,
        "POST",
        &format!("/api/v1/channels/{ch}/messages"),
        Some(&subject),
        Some(json!({ "content": "still readable" })),
    )
    .await;

    let (_, _, instance_admin) = seed_and_login(&app, &state, "exp-instance", true).await;
    let (status, body) = send(
        &app,
        "DELETE",
        &format!("/api/v1/admin/users/{subject_id}/data"),
        Some(&instance_admin),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");

    let messages: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM messages WHERE user_id = $1")
        .bind(subject_id)
        .fetch_one(&state.pool)
        .await
        .expect("count");
    assert_eq!(
        messages, 1,
        "hard-deleting one participant makes every conversation they were in unreadable"
    );

    let email: String = sqlx::query_scalar("SELECT email FROM users WHERE id = $1")
        .bind(subject_id)
        .fetch_one(&state.pool)
        .await
        .expect("email");
    assert!(email.ends_with("@invalid"), "the person is gone: {email}");

    let (status, _) = send(&app, "GET", "/api/v1/users/me", Some(&subject), None).await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "and their sessions with them"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn hard_delete_removes_the_messages(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "exp-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Export WS").await;
    let ch = seed_channel(&state, ws, owner_id, "main", false).await;

    let (subject_id, subject_email) = seed(&state, "exp-subject", false).await;
    add_ws_member(&state, ws, subject_id, "member").await;
    let subject = login(&app, &subject_email, PASSWORD).await;
    send(
        &app,
        "POST",
        &format!("/api/v1/channels/{ch}/messages"),
        Some(&subject),
        Some(json!({ "content": "will be gone" })),
    )
    .await;

    let (_, _, instance_admin) = seed_and_login(&app, &state, "exp-instance", true).await;
    let (status, _) = send(
        &app,
        "DELETE",
        &format!("/api/v1/admin/users/{subject_id}/data"),
        Some(&instance_admin),
        Some(json!({ "hard_delete": true })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let messages: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM messages WHERE user_id = $1")
        .bind(subject_id)
        .fetch_one(&state.pool)
        .await
        .expect("count");
    assert_eq!(messages, 0);

    let audited: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM audit_log WHERE action = 'user.data_erased'")
            .fetch_one(&state.pool)
            .await
            .expect("count");
    assert_eq!(audited, 1);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn hard_delete_leaves_nothing_they_wrote_reacted_or_uploaded(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner) = seed_and_login(&app, &state, "exp-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Erase WS").await;
    let ch = seed_channel(&state, ws, owner_id, "main", false).await;
    let (subject_id, subject_email) = seed(&state, "exp-subject", false).await;
    add_ws_member(&state, ws, subject_id, "member").await;
    let subject = login(&app, &subject_email, PASSWORD).await;

    let (_, question) = send(
        &app,
        "POST",
        &format!("/api/v1/channels/{ch}/messages"),
        Some(&subject),
        Some(json!({ "content": "my first draft" })),
    )
    .await;
    let question_id = question["id"].as_str().unwrap().to_string();
    let (status, _) = send(
        &app,
        "PATCH",
        &format!("/api/v1/messages/{question_id}"),
        Some(&subject),
        Some(json!({ "content": "my second draft" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    send(
        &app,
        "POST",
        &format!("/api/v1/channels/{ch}/messages"),
        Some(&owner),
        Some(json!({ "content": "an answer", "thread_parent_id": question_id })),
    )
    .await;
    let (_, theirs) = send(
        &app,
        "POST",
        &format!("/api/v1/channels/{ch}/messages"),
        Some(&owner),
        Some(json!({ "content": "someone else's" })),
    )
    .await;
    let (status, _) = send(
        &app,
        "POST",
        &format!(
            "/api/v1/messages/{}/reactions",
            theirs["id"].as_str().unwrap()
        ),
        Some(&subject),
        Some(json!({ "emoji": "👍" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let file_id = super::file_search::upload_bytes(
        &app,
        ws,
        &subject,
        "notes.txt",
        "text/plain",
        b"private notes",
    )
    .await;
    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/channels/{ch}/messages"),
        Some(&subject),
        Some(json!({ "content": "attached", "attachment_ids": [file_id] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let storage_key: String =
        sqlx::query_scalar("SELECT storage_key FROM files WHERE user_id = $1")
            .bind(subject_id)
            .fetch_one(&state.pool)
            .await
            .expect("the upload");

    let (_, _, instance_admin) = seed_and_login(&app, &state, "exp-instance", true).await;
    let (status, erased) = send(
        &app,
        "DELETE",
        &format!("/api/v1/admin/users/{subject_id}/data"),
        Some(&instance_admin),
        Some(json!({ "hard_delete": true })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{erased:?}");
    assert_eq!(erased["removed"]["edits"], 1);
    assert_eq!(erased["removed"]["reactions"], 1);
    assert_eq!(erased["removed"]["files"], 1);

    let question_uuid = Uuid::parse_str(&question_id).unwrap();
    let (content, edits): (String, i64) = sqlx::query_as(
        "SELECT m.content, (SELECT COUNT(*) FROM message_edits e WHERE e.message_id = m.id) FROM messages m WHERE m.id = $1",
    )
    .bind(question_uuid)
    .fetch_one(&state.pool)
    .await
    .expect("the answered question stays as a tombstone");
    assert_eq!(content, "");
    assert_eq!(edits, 0, "and its earlier versions go with the text");
    let reactions: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM reactions WHERE user_id = $1")
        .bind(subject_id)
        .fetch_one(&state.pool)
        .await
        .expect("count");
    assert_eq!(reactions, 0);
    let files: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM files WHERE user_id = $1")
        .bind(subject_id)
        .fetch_one(&state.pool)
        .await
        .expect("count");
    assert_eq!(files, 0);
    assert!(
        state.file_storage.download(&storage_key).await.is_err(),
        "the object goes with the row"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn an_admin_lists_the_workspaces_exports_and_nobody_elses(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner) = seed_and_login(&app, &state, "exp-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Export WS").await;
    let other = seed_workspace(&state, owner_id, "Other WS").await;

    let (admin_id, admin_email) = seed(&state, "exp-admin", false).await;
    add_ws_member(&state, ws, admin_id, "admin").await;
    let admin = login(&app, &admin_email, PASSWORD).await;
    let (member_id, member_email) = seed(&state, "exp-member", false).await;
    add_ws_member(&state, ws, member_id, "member").await;
    let member = login(&app, &member_email, PASSWORD).await;

    for target in [ws, other] {
        let (status, body) = send(
            &app,
            "POST",
            &format!("/api/v1/workspaces/{target}/exports"),
            Some(&owner),
            Some(json!({})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body:?}");
    }
    run_pending_export(&state).await;

    let list = format!("/api/v1/workspaces/{ws}/exports");
    let (status, body) = send(&app, "GET", &list, Some(&owner), None).await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    let rows = body["data"].as_array().expect("rows");
    assert_eq!(rows.len(), 1, "the other workspace's export is not here");
    assert_eq!(rows[0]["export"]["workspace_id"], json!(ws));

    let (status, body) = send(&app, "GET", &list, Some(&admin), None).await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    let rows = body["data"].as_array().expect("rows");
    assert_eq!(rows.len(), 1, "an admin sees that it exists");
    assert!(
        rows[0]["download_url"].is_null(),
        "but the link goes only to whoever asked for it"
    );

    let (status, _) = send(&app, "GET", &list, Some(&member), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _) = send(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{other}/exports"),
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "not a member there");

    let (_, body) = send(&app, "GET", &list, Some(&owner), None).await;
    assert!(
        body["data"][0]["download_url"]
            .as_str()
            .is_some_and(|url| url.contains("/api/v1/exports/download/")),
        "the requester gets the link once it is ready: {body:?}"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_person_export_an_admin_started_is_listed_with_the_workspace(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "exp-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Export WS").await;
    let (root_id, root_email) = seed(&state, "exp-root", true).await;
    add_ws_member(&state, ws, root_id, "admin").await;
    let root = login(&app, &root_email, PASSWORD).await;
    let (member_id, _) = seed(&state, "exp-subject", false).await;
    add_ws_member(&state, ws, member_id, "member").await;
    let (stranger_id, _) = seed(&state, "exp-stranger", false).await;

    for subject in [member_id, stranger_id] {
        let (status, body) = send(
            &app,
            "POST",
            &format!("/api/v1/users/{subject}/exports"),
            Some(&root),
            Some(json!({})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body:?}");
    }

    let (status, body) = send(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{ws}/exports"),
        Some(&root),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    let rows = body["data"].as_array().expect("rows");
    assert_eq!(rows.len(), 1, "only the member of this workspace: {body:?}");
    assert_eq!(rows[0]["export"]["subject_user_id"], json!(member_id));
}

async fn attach_file(
    state: &crate::state::AppState,
    ws: Uuid,
    user_id: Uuid,
    message_id: &str,
    name: &str,
    age_days: i32,
) {
    sqlx::query(
        "INSERT INTO files (message_id, user_id, workspace_id, filename, storage_key, mime_type, size_bytes, created_at)
         VALUES ($1::uuid, $2, $3, $4, $4, 'text/plain', 1, NOW() - make_interval(days => $5))",
    )
    .bind(message_id)
    .bind(user_id)
    .bind(ws)
    .bind(name)
    .bind(age_days)
    .execute(&state.pool)
    .await
    .expect("file");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn files_follow_the_same_dm_rule_and_dates_as_messages(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner) = seed_and_login(&app, &state, "exp-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Export WS").await;
    let ch = seed_channel(&state, ws, owner_id, "main", false).await;
    let (other_id, _) = seed(&state, "exp-other", false).await;
    add_ws_member(&state, ws, other_id, "member").await;

    let (_, conv) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/conversations"),
        Some(&owner),
        Some(json!({ "participant_ids": [other_id] })),
    )
    .await;
    let conv_id = conv["id"].as_str().expect("id").to_string();
    let (_, in_dm) = send(
        &app,
        "POST",
        &format!("/api/v1/channels/{conv_id}/messages"),
        Some(&owner),
        Some(json!({ "content": "the contract, privately" })),
    )
    .await;
    let (_, in_channel) = send(
        &app,
        "POST",
        &format!("/api/v1/channels/{ch}/messages"),
        Some(&owner),
        Some(json!({ "content": "the plan" })),
    )
    .await;
    let in_dm = in_dm["id"].as_str().expect("id");
    let in_channel = in_channel["id"].as_str().expect("id");
    attach_file(&state, ws, owner_id, in_dm, "private.pdf", 0).await;
    attach_file(&state, ws, owner_id, in_channel, "plan.pdf", 0).await;
    attach_file(&state, ws, owner_id, in_channel, "old-plan.pdf", 30).await;

    send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/exports"),
        Some(&owner),
        Some(json!({})),
    )
    .await;
    let without = manifest_of(&state, run_pending_export(&state).await).await;
    assert_eq!(
        without["files"]["files.jsonl"]["rows"], 2,
        "a file posted in a DM is as private as the DM"
    );

    send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/exports"),
        Some(&owner),
        Some(json!({ "include_dms": true })),
    )
    .await;
    let with = manifest_of(&state, run_pending_export(&state).await).await;
    assert_eq!(with["files"]["files.jsonl"]["rows"], 3);

    let since = (chrono::Utc::now() - chrono::Duration::days(7)).to_rfc3339();
    send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/exports"),
        Some(&owner),
        Some(json!({ "since": since })),
    )
    .await;
    let recent = manifest_of(&state, run_pending_export(&state).await).await;
    assert_eq!(
        recent["files"]["files.jsonl"]["rows"], 1,
        "the date range applies to files too"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn edits_and_reactions_follow_their_messages_dates(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner) = seed_and_login(&app, &state, "exp-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Export WS").await;
    let ch = seed_channel(&state, ws, owner_id, "main", false).await;

    for (content, age_days) in [("this week", 0), ("last month", 30)] {
        let (_, message) = send(
            &app,
            "POST",
            &format!("/api/v1/channels/{ch}/messages"),
            Some(&owner),
            Some(json!({ "content": content })),
        )
        .await;
        let id = Uuid::parse_str(message["id"].as_str().expect("id")).expect("uuid");
        sqlx::query(
            "UPDATE messages SET created_at = NOW() - make_interval(days => $2) WHERE id = $1",
        )
        .bind(id)
        .bind(age_days)
        .execute(&state.pool)
        .await
        .expect("backdate");
        sqlx::query("INSERT INTO reactions (message_id, user_id, emoji) VALUES ($1, $2, '👍')")
            .bind(id)
            .bind(owner_id)
            .execute(&state.pool)
            .await
            .expect("reaction");
        sqlx::query(
            "INSERT INTO message_edits (message_id, previous_content, edited_by) VALUES ($1, 'draft', $2)",
        )
        .bind(id)
        .bind(owner_id)
        .execute(&state.pool)
        .await
        .expect("edit");
    }

    let since = (chrono::Utc::now() - chrono::Duration::days(7)).to_rfc3339();
    send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/exports"),
        Some(&owner),
        Some(json!({ "since": since })),
    )
    .await;
    let recent = manifest_of(&state, run_pending_export(&state).await).await;
    assert_eq!(recent["files"]["messages.jsonl"]["rows"], 1);
    assert_eq!(
        recent["files"]["reactions.jsonl"]["rows"], 1,
        "a reaction goes with its message"
    );
    assert_eq!(
        recent["files"]["message_edits.jsonl"]["rows"], 1,
        "and so does its edit history"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn an_erase_leaves_no_passkey_keyword_push_subscription_or_poll(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner) = seed_and_login(&app, &state, "exp-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Erase WS").await;
    let ch = seed_channel(&state, ws, owner_id, "main", false).await;
    let (subject_id, subject_email) = seed(&state, "exp-subject", false).await;
    add_ws_member(&state, ws, subject_id, "member").await;
    let subject = login(&app, &subject_email, PASSWORD).await;

    sqlx::query(
        "INSERT INTO passkeys (user_id, credential_id, credential, name) VALUES ($1, $2, '{}', 'Work laptop')",
    )
    .bind(subject_id)
    .bind(subject_id.as_bytes().to_vec())
    .execute(&state.pool)
    .await
    .expect("a passkey");
    sqlx::query(
        "INSERT INTO user_totp (user_id, secret_encrypted, nonce) VALUES ($1, '\\x00', '\\x00')",
    )
    .bind(subject_id)
    .execute(&state.pool)
    .await
    .expect("an authenticator");
    sqlx::query(
        "INSERT INTO totp_recovery_codes (user_id, code_hash) VALUES ($1, 'hash'), ($1, 'hash')",
    )
    .bind(subject_id)
    .execute(&state.pool)
    .await
    .expect("recovery codes");
    sqlx::query(
        "INSERT INTO push_subscriptions (user_id, endpoint, p256dh, auth) VALUES ($1, 'https://push.example/' || $1, 'key', 'auth')",
    )
    .bind(subject_id)
    .execute(&state.pool)
    .await
    .expect("a push subscription");
    sqlx::query(
        "INSERT INTO push_devices (user_id, platform, token, key_id, p256dh, auth) VALUES ($1, 'android', 'fcm-' || $1, 'k1', 'key', 'auth')",
    )
    .bind(subject_id)
    .execute(&state.pool)
    .await
    .expect("a phone");
    sqlx::query("UPDATE users SET timezone = 'Europe/Belgrade', preferences = '{\"theme\":\"dark\"}' WHERE id = $1")
        .bind(subject_id)
        .execute(&state.pool)
        .await
        .expect("preferences");
    let (status, _) = send(
        &app,
        "PUT",
        &format!("/api/v1/workspaces/{ws}/notification-keywords"),
        Some(&subject),
        Some(json!({ "keywords": ["divorce lawyer"] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/sidebar/sections"),
        Some(&subject),
        Some(json!({ "name": "Job hunt" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, poll) = send(
        &app,
        "POST",
        &format!("/api/v1/channels/{ch}/polls"),
        Some(&subject),
        Some(json!({ "question": "Should I quit?", "options": ["Yes", "No"] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{poll:?}");
    let poll_message = poll["id"].as_str().unwrap().to_string();
    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/channels/{ch}/messages"),
        Some(&owner),
        Some(json!({ "content": "please don't", "thread_parent_id": poll_message })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (_, _, instance_admin) = seed_and_login(&app, &state, "exp-instance", true).await;
    let (status, erased) = send(
        &app,
        "DELETE",
        &format!("/api/v1/admin/users/{subject_id}/data"),
        Some(&instance_admin),
        Some(json!({ "hard_delete": true })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{erased:?}");
    assert_eq!(
        erased["account"],
        json!({
            "passkeys": 1,
            "authenticators": 1,
            "recovery_codes": 2,
            "keywords": 1,
            "push_subscriptions": 1,
            "push_devices": 1,
            "sidebar_sections": 1,
            "photos": 0,
            "profile_fields": 0,
            "drafts": 0,
            "searches": 0,
            "calendar_events": 0,
        })
    );
    assert_eq!(erased["removed"]["polls"], 1);

    for query in [
        "SELECT COUNT(*) FROM passkeys WHERE user_id = $1",
        "SELECT COUNT(*) FROM user_totp WHERE user_id = $1",
        "SELECT COUNT(*) FROM totp_recovery_codes WHERE user_id = $1",
        "SELECT COUNT(*) FROM notification_keywords WHERE user_id = $1",
        "SELECT COUNT(*) FROM push_subscriptions WHERE user_id = $1",
        "SELECT COUNT(*) FROM push_devices WHERE user_id = $1",
        "SELECT COUNT(*) FROM sidebar_sections WHERE user_id = $1",
    ] {
        let left: i64 = sqlx::query_scalar(query)
            .bind(subject_id)
            .fetch_one(&state.pool)
            .await
            .expect("count");
        assert_eq!(left, 0, "{query}");
    }
    let (timezone, preferences): (Option<String>, serde_json::Value) =
        sqlx::query_as("SELECT timezone, preferences FROM users WHERE id = $1")
            .bind(subject_id)
            .fetch_one(&state.pool)
            .await
            .expect("the account");
    assert_eq!((timezone, preferences), (None, json!({})));

    let poll_message = Uuid::parse_str(&poll_message).unwrap();
    let kept: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM messages WHERE id = $1")
        .bind(poll_message)
        .fetch_one(&state.pool)
        .await
        .expect("count");
    assert_eq!(kept, 1, "the answered poll stays as a tombstone");
    let polls: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM polls WHERE message_id = $1")
        .bind(poll_message)
        .fetch_one(&state.pool)
        .await
        .expect("count");
    let options: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM poll_options o JOIN polls p ON p.id = o.poll_id WHERE p.message_id = $1",
    )
    .bind(poll_message)
    .fetch_one(&state.pool)
    .await
    .expect("count");
    assert_eq!((polls, options), (0, 0), "but its question and options go");

    let audited: serde_json::Value = sqlx::query_scalar(
        "SELECT details FROM audit_log WHERE action = 'user.data_erased' AND resource_id = $1",
    )
    .bind(subject_id)
    .fetch_one(&state.pool)
    .await
    .expect("the audit row");
    assert_eq!(audited["account"], erased["account"]);
}

fn archive_file(tar: &[u8], name: &str) -> String {
    let mut at = 0;
    while at + 512 <= tar.len() {
        let header = &tar[at..at + 512];
        let entry = String::from_utf8_lossy(&header[..100])
            .trim_end_matches('\0')
            .to_string();
        if entry.is_empty() {
            break;
        }
        let size = usize::from_str_radix(
            String::from_utf8_lossy(&header[124..136])
                .trim_end_matches(['\0', ' '])
                .trim(),
            8,
        )
        .expect("an octal size");
        let body = &tar[at + 512..at + 512 + size];
        if entry == name {
            return String::from_utf8(body.to_vec()).expect("text");
        }
        at += 512 + size.div_ceil(512) * 512;
    }
    panic!("{name} is not in the archive");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn an_export_names_the_author_of_every_message_even_one_who_left(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, owner_email, owner) = seed_and_login(&app, &state, "exp-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Export WS").await;
    let ch = seed_channel(&state, ws, owner_id, "main", false).await;
    let (gone_id, gone_email) = seed(&state, "exp-gone", false).await;
    add_ws_member(&state, ws, gone_id, "member").await;
    let gone = login(&app, &gone_email, PASSWORD).await;
    let (outsider_id, _) = seed(&state, "exp-outsider", false).await;

    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/channels/{ch}/messages"),
        Some(&gone),
        Some(json!({ "content": "my last words here" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = send(
        &app,
        "DELETE",
        &format!("/api/v1/workspaces/{ws}/members/{gone_id}"),
        Some(&gone),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");

    let (status, body) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/exports"),
        Some(&owner),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    let id = run_pending_export(&state).await;
    let job = state
        .export_repo
        .find(id)
        .await
        .expect("find")
        .expect("job");
    let (tar, _) = state
        .file_storage
        .download(&job.storage_key.expect("an archive"))
        .await
        .expect("the archive");

    let people: Vec<serde_json::Value> = archive_file(&tar, "users.jsonl")
        .lines()
        .map(|line| serde_json::from_str(line).expect("a row"))
        .collect();
    let named = |id: Uuid| {
        people
            .iter()
            .find(|person| person["id"] == json!(id))
            .cloned()
    };
    let author = named(gone_id).expect("the author who left is named");
    assert_eq!(author["email"], json!(gone_email));
    assert!(author["name"].is_string(), "{author:?}");
    assert_eq!(
        named(owner_id).expect("the owner")["email"],
        json!(owner_email)
    );
    assert!(
        named(outsider_id).is_none(),
        "nobody the export does not mention"
    );

    let manifest = manifest_of(&state, id).await;
    assert_eq!(
        manifest["files"]["users.jsonl"]["rows"],
        json!(people.len())
    );
}
