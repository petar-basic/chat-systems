use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use axum::http::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use crate::http_tests::common::*;
use crate::state::AppState;

use super::files::{OfflineSlack, SlackClient};
use super::models::ImportReport;
use super::service::Import;
use super::source::{DirectorySource, ZipSource};

/// Stands in for Slack, so an import can be tested without one.
struct StubSlack {
    body: Vec<u8>,
    emoji: HashMap<String, String>,
}

impl StubSlack {
    fn new() -> Self {
        Self {
            body: b"deploy log body".to_vec(),
            emoji: HashMap::new(),
        }
    }

    fn with_emoji(emoji: &[(&str, &str)]) -> Self {
        Self {
            emoji: emoji
                .iter()
                .map(|(name, url)| ((*name).to_string(), (*url).to_string()))
                .collect(),
            ..Self::new()
        }
    }
}

#[async_trait]
impl SlackClient for StubSlack {
    async fn fetch(&self, _url: &str, _max_bytes: usize) -> Result<Vec<u8>, String> {
        Ok(self.body.clone())
    }

    async fn custom_emoji(&self) -> Result<HashMap<String, String>, String> {
        Ok(self.emoji.clone())
    }
}

/// A hand-written export covering what actually breaks importers: a thread, a
/// reaction, a pin, a file, a bot, a deleted account with no email, a channel
/// whose name our rules reject, and a join notice nobody wrote.
struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn write() -> Self {
        let root = std::env::temp_dir().join(format!("slack-export-{}", Uuid::new_v4()));
        // Slack's own folder names: the channel name for a channel, the
        // conversation id for a DM.
        std::fs::create_dir_all(root.join("general-chat")).expect("fixture directory");
        std::fs::create_dir_all(root.join("incident-2023")).expect("private directory");
        std::fs::create_dir_all(root.join("D01ANAIVAN")).expect("dm directory");

        let users = json!([
            {
                "id": "U1",
                "name": "ana",
                "profile": { "email": "ana@dev.local", "real_name": "Ana Marić" }
            },
            {
                "id": "U2",
                "name": "ivan",
                "profile": { "email": "ivan@dev.local", "real_name": "Ivan Novak" }
            },
            {
                "id": "U3",
                "name": "ghost",
                "deleted": true,
                "profile": { "real_name": "Nobody" }
            },
            {
                "id": "B1",
                "name": "buildbot",
                "is_bot": true,
                "profile": { "email": "bot@dev.local" }
            }
        ]);
        std::fs::write(
            root.join("users.json"),
            serde_json::to_vec_pretty(&users).expect("users json"),
        )
        .expect("write users");

        let channels = json!([
            {
                "id": "C1",
                "name": "general-chat",
                "members": ["U1", "U2"],
                "topic": { "value": "everything else" },
                "purpose": { "value": "the default channel" }
            }
        ]);
        std::fs::write(
            root.join("channels.json"),
            serde_json::to_vec_pretty(&channels).expect("channels json"),
        )
        .expect("write channels");

        // Private channels live in their own listing, and an export that has
        // them and an export that does not are both normal.
        let groups = json!([
            {
                "id": "G1",
                "name": "incident-2023",
                "members": ["U1", "U2"],
                "topic": { "value": "" },
                "purpose": { "value": "the bad week" }
            }
        ]);
        std::fs::write(
            root.join("groups.json"),
            serde_json::to_vec_pretty(&groups).expect("groups json"),
        )
        .expect("write groups");

        let dms = json!([{ "id": "D01ANAIVAN", "members": ["U1", "U2"] }]);
        std::fs::write(
            root.join("dms.json"),
            serde_json::to_vec_pretty(&dms).expect("dms json"),
        )
        .expect("write dms");

        let day = json!([
            {
                "type": "message",
                "subtype": "channel_join",
                "user": "U1",
                "text": "<@U1> has joined the channel",
                "ts": "1700000000.000100"
            },
            {
                "type": "message",
                "user": "U1",
                "text": "*deploy* is out, see <https://example.com|the notes> <@U2>",
                "ts": "1700000100.000100",
                "reactions": [{ "name": "tada", "users": ["U2"] }],
                "pinned_to": ["C1"]
            },
            {
                "type": "message",
                "user": "U2",
                "text": "on it",
                "ts": "1700000200.000100",
                "thread_ts": "1700000100.000100"
            },
            {
                "type": "message",
                "user": "U2",
                "text": "here is the log",
                "ts": "1700000300.000100",
                "files": [{
                    "name": "deploy.log",
                    "mimetype": "text/plain",
                    "url_private_download": "https://files.slack.test/deploy.log"
                }]
            },
            {
                "type": "message",
                "user": "U3",
                "text": "from an account with no address",
                "ts": "1700000400.000100"
            },
            {
                "type": "message",
                "subtype": "bot_message",
                "bot_id": "B1",
                "username": "buildbot",
                "text": "build 412 passed",
                "ts": "1700000500.000100"
            },
            {
                "type": "message",
                "user": "U1",
                "text": "the screenshot is gone",
                "ts": "1700000600.000100",
                "files": [{
                    "id": "F9",
                    "name": "screenshot.png",
                    "mimetype": "image/png",
                    "mode": "tombstone",
                    "is_tombstoned": true
                }]
            }
        ]);
        std::fs::write(
            root.join("general-chat").join("2023-11-14.json"),
            serde_json::to_vec_pretty(&day).expect("day json"),
        )
        .expect("write day");

        let private_day = json!([
            {
                "type": "message",
                "user": "U2",
                "text": "postmortem is drafted",
                "ts": "1700100000.000100"
            }
        ]);
        std::fs::write(
            root.join("incident-2023").join("2023-11-15.json"),
            serde_json::to_vec_pretty(&private_day).expect("private day json"),
        )
        .expect("write private day");

        let dm_day = json!([
            {
                "type": "message",
                "user": "U1",
                "text": "can you take the on-call swap?",
                "ts": "1700200000.000100"
            },
            {
                "type": "message",
                "user": "U2",
                "text": "yes",
                "ts": "1700200100.000100"
            }
        ]);
        std::fs::write(
            root.join("D01ANAIVAN").join("2023-11-16.json"),
            serde_json::to_vec_pretty(&dm_day).expect("dm day json"),
        )
        .expect("write dm day");

        Self { root }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

async fn import(state: &Arc<AppState>, ws: Uuid, root: &PathBuf, dry_run: bool) -> ImportReport {
    let slack = StubSlack::new();
    let mut source = DirectorySource::new(root);
    Import::open(state, &slack, ws, dry_run)
        .await
        .expect("the workspace exists")
        .run(&mut source)
        .await
        .expect("import runs")
}

#[test_macros::db_test(migrations = "../migrations")]
async fn an_export_arrives_as_channels_messages_threads_reactions_and_pins(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "import-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Imported").await;
    // The account that already exists is matched, not duplicated.
    let existing = seed_user(&state, "ana@dev.local", false).await;

    let fixture = Fixture::write();
    let report = import(&state, ws, &fixture.root, false).await;

    assert_eq!(report.users_matched, 1, "ana already had an account");
    assert_eq!(report.users_created, 1, "ivan did not");
    assert_eq!(
        report.channels_created, 2,
        "the private channel comes from groups.json"
    );
    assert_eq!(report.conversations_created, 1, "the DM is a conversation");
    assert_eq!(
        report.messages_imported, 8,
        "five in the channel, one private, two in the DM — the join notice is not a message"
    );
    assert_eq!(report.threads_resolved, 1);
    assert_eq!(report.reactions, 1);
    assert_eq!(report.pins, 1);
    assert_eq!(report.files_imported, 1);

    let private_type: String = sqlx::query_scalar(
        "SELECT channel_type::text FROM channels WHERE workspace_id = $1 AND name = 'incident-2023'",
    )
    .bind(ws)
    .fetch_one(&state.pool)
    .await
    .expect("the private channel was imported");
    assert_eq!(private_type, "private", "and stayed private");

    let dm_messages: Vec<String> = sqlx::query_scalar(
        r"SELECT m.content FROM messages m
          JOIN channels c ON c.id = m.channel_id
          WHERE c.workspace_id = $1 AND c.channel_type IN ('dm', 'group_dm')
          ORDER BY m.created_at",
    )
    .bind(ws)
    .fetch_all(&state.pool)
    .await
    .expect("dm messages");
    assert_eq!(
        dm_messages,
        vec!["can you take the on-call swap?", "yes"],
        "the DM landed in a dm channel, not in one everybody can see"
    );

    let channel_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM channels WHERE workspace_id = $1 AND name = 'general-chat'",
    )
    .bind(ws)
    .fetch_one(&state.pool)
    .await
    .expect("the channel was renamed to something the rules allow");

    let messages = state
        .message_repo
        .list_channel_messages(channel_id, 50, None)
        .await
        .expect("messages");
    let root_message = messages
        .iter()
        .find(|m| m.content.starts_with("**deploy**"))
        .expect("the announcement is there");

    assert!(
        root_message
            .content
            .contains("[the notes](https://example.com)"),
        "the link keeps its label: {}",
        root_message.content
    );
    assert!(
        root_message.content.contains("@[Ivan Novak]("),
        "a mention resolves to the imported account: {}",
        root_message.content
    );
    assert_eq!(root_message.user_id, existing, "authorship is preserved");
    assert!(root_message.is_pinned);
    assert_eq!(root_message.reply_count, 1);
    assert_eq!(
        root_message.created_at.timestamp(),
        1_700_000_100,
        "the message keeps the moment it was written"
    );

    assert!(
        !messages.iter().any(|m| m.content.contains("has joined")),
        "a join notice is Slack's record of an event, not something anybody wrote"
    );

    let reactions = state
        .message_repo
        .list_reactions(root_message.id)
        .await
        .expect("reactions");
    assert_eq!(reactions.len(), 1);
    assert_eq!(reactions[0].emoji, "🎉");

    let attachment: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM files WHERE workspace_id = $1 AND filename = 'deploy.log'",
    )
    .bind(ws)
    .fetch_one(&state.pool)
    .await
    .expect("count files");
    assert_eq!(attachment, 1, "the attachment was fetched and stored");

    // An imported account is one nobody can sign into until they claim it
    // through the invite flow.
    let imported_status: String = sqlx::query_scalar(
        "SELECT status::text FROM users WHERE email = 'ivan@dev.local' AND password_hash IS NULL",
    )
    .fetch_one(&state.pool)
    .await
    .expect("the imported account exists");
    assert_eq!(imported_status, "pending");

    assert_eq!(report.users_suspended, 1, "the account that left Slack");
    let (status, name): (String, String) = sqlx::query_as(
        "SELECT u.status::text, u.display_name FROM users u
           JOIN slack_users s ON s.user_id = u.id
          WHERE s.workspace_id = $1 AND s.slack_user_id = 'U3'",
    )
    .bind(ws)
    .fetch_one(&state.pool)
    .await
    .expect("the departed account exists");
    assert_eq!(status, "suspended", "nobody can sign into it");
    assert_eq!(name, "Nobody", "and their name stays on what they wrote");
    assert!(
        messages
            .iter()
            .any(|m| m.content == "from an account with no address"),
        "their message is kept"
    );
    assert!(
        report.skipped.iter().any(|s| s.why.contains("a bot")),
        "so is the bot"
    );
    assert!(
        report
            .skipped
            .iter()
            .any(|s| s.why.contains("posted by an integration")),
        "and the message that bot posted, with the reason it has no author: {:?}",
        report.skipped
    );
    assert!(
        report
            .skipped
            .iter()
            .any(|s| s.what.contains("screenshot.png") && s.why.contains("deleted in Slack")),
        "a tombstoned file says what happened to it rather than failing to download: {:?}",
        report.skipped
    );
}

const BOUNDARY: &str = "----chatsystemsimporttest";

/// Uploading the export is a multipart form, the same shape the browser sends.
async fn send_multipart(
    app: &axum::Router,
    uri: &str,
    token: &str,
    archive: &[u8],
    dry_run: bool,
) -> (StatusCode, serde_json::Value) {
    send_multipart_named(app, uri, token, archive, dry_run, None).await
}

async fn send_multipart_named(
    app: &axum::Router,
    uri: &str,
    token: &str,
    archive: &[u8],
    dry_run: bool,
    workspace_name: Option<&str>,
) -> (StatusCode, serde_json::Value) {
    let mut body = Vec::new();
    body.extend_from_slice(
        format!(
            "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"dry_run\"\r\n\r\n{dry_run}\r\n"
        )
        .as_bytes(),
    );
    if let Some(name) = workspace_name {
        body.extend_from_slice(
            format!(
                "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"workspace_name\"\r\n\r\n{name}\r\n"
            )
            .as_bytes(),
        );
    }
    body.extend_from_slice(
        format!(
            "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"archive\"; filename=\"acme-export.zip\"\r\nContent-Type: application/zip\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(archive);
    body.extend_from_slice(format!("\r\n--{BOUNDARY}--\r\n").as_bytes());

    let request = axum::http::Request::builder()
        .method("POST")
        .uri(uri)
        .header(axum::http::header::AUTHORIZATION, format!("Bearer {token}"))
        .header(
            axum::http::header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={BOUNDARY}"),
        )
        .body(axum::body::Body::from(body))
        .expect("build request");

    let response = tower::ServiceExt::oneshot(app.clone(), request)
        .await
        .expect("send");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("read body");
    let value = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
    (status, value)
}

/// The documented input is a ZIP, so the ZIP path is what the acceptance test
/// should exercise; a directory is the convenience.
fn zip_of(root: &PathBuf) -> PathBuf {
    let target = root.with_extension("zip");
    let file = std::fs::File::create(&target).expect("create the zip");
    let mut writer = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);

    let mut stack = vec![root.clone()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("read the fixture") {
            let entry = entry.expect("entry");
            let path = entry.path();
            let name = path
                .strip_prefix(root)
                .expect("inside the fixture")
                .to_string_lossy()
                .to_string();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            writer.start_file(name, options).expect("start the entry");
            let bytes = std::fs::read(&path).expect("read the entry");
            std::io::Write::write_all(&mut writer, &bytes).expect("write the entry");
        }
    }
    writer.finish().expect("finish the zip");
    target
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_channel_merges_only_into_one_of_the_same_kind(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "import-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Imported").await;
    let public_general = seed_channel(&state, ws, owner_id, "general-chat", false).await;
    let public_incident = seed_channel(&state, ws, owner_id, "incident-2023", false).await;

    let fixture = Fixture::write();
    let report = import(&state, ws, &fixture.root, false).await;

    assert_eq!(report.channels_reused, 1, "the public channel merges");
    assert_eq!(report.channels_created, 1, "the private one does not");
    assert!(
        report
            .notes
            .iter()
            .any(|n| n.contains("#incident-2023") && n.contains("#incident-2023-slack")),
        "the rename is reported: {:?}",
        report.notes
    );

    let landed: String = sqlx::query_scalar(
        "SELECT channel_type::text FROM channels WHERE workspace_id = $1 AND name = 'incident-2023-slack'",
    )
    .bind(ws)
    .fetch_one(&state.pool)
    .await
    .expect("the private history has a channel of its own");
    assert_eq!(landed, "private");

    let leaked: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM messages WHERE channel_id = $1")
        .bind(public_incident)
        .fetch_one(&state.pool)
        .await
        .expect("count");
    assert_eq!(leaked, 0, "no private message lands in the public channel");

    let merged: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM messages WHERE channel_id = $1")
        .bind(public_general)
        .fetch_one(&state.pool)
        .await
        .expect("count");
    assert!(
        merged > 0,
        "the public history merges into the public channel"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_second_run_neither_archives_a_merged_channel_nor_opens_a_private_one(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "import-again", false).await;
    let ws = seed_workspace(&state, owner_id, "Imported").await;
    seed_channel(&state, ws, owner_id, "general-chat", false).await;
    let incident = seed_channel(&state, ws, owner_id, "incident-2023", true).await;

    let fixture = Fixture::write();
    let channels = json!([
        { "id": "C1", "name": "general-chat", "is_archived": true, "members": ["U1", "U2"] },
        { "id": "C2", "name": "old-launch", "is_archived": true, "members": ["U1"] }
    ]);
    std::fs::write(
        fixture.root.join("channels.json"),
        serde_json::to_vec(&channels).expect("channels json"),
    )
    .expect("write channels");
    std::fs::create_dir_all(fixture.root.join("old-launch")).expect("archived directory");

    let first = import(&state, ws, &fixture.root, false).await;
    let second = import(&state, ws, &fixture.root, false).await;
    assert_eq!(
        first.channels_archived, 1,
        "only the channel the import made is archived"
    );
    assert_eq!(
        second.channels_archived, 0,
        "and only by the run that made it"
    );
    assert!(
        first
            .notes
            .iter()
            .any(|n| n.contains("#incident-2023-slack") && n.contains("private")),
        "the separate private channel is reported: {:?}",
        first.notes
    );

    let state_of: Vec<(String, bool)> = sqlx::query_as(
        "SELECT name, is_archived FROM channels WHERE workspace_id = $1 AND name IN ('general-chat', 'old-launch') ORDER BY name",
    )
    .bind(ws)
    .fetch_all(&state.pool)
    .await
    .expect("channels");
    assert_eq!(
        state_of,
        vec![("general-chat".into(), false), ("old-launch".into(), true)],
        "the channel that was here stays open after a second run"
    );

    let members: Vec<Uuid> =
        sqlx::query_scalar("SELECT user_id FROM channel_members WHERE channel_id = $1")
            .bind(incident)
            .fetch_all(&state.pool)
            .await
            .expect("members");
    assert_eq!(
        members,
        vec![owner_id],
        "nobody from Slack joins the private channel"
    );
    let landed: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM messages WHERE channel_id = $1")
        .bind(incident)
        .fetch_one(&state.pool)
        .await
        .expect("count");
    assert_eq!(landed, 0, "and none of Slack's history lands in it");
    let kind: String = sqlx::query_scalar(
        "SELECT channel_type::text FROM channels WHERE workspace_id = $1 AND name = 'incident-2023-slack'",
    )
    .bind(ws)
    .fetch_one(&state.pool)
    .await
    .expect("the private history has a channel of its own");
    assert_eq!(kind, "private");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_second_run_keeps_the_type_an_admin_chose_here(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner) = seed_and_login(&app, &state, "import-type", false).await;
    let ws = seed_workspace(&state, owner_id, "Imported").await;
    let fixture = Fixture::write();
    import(&state, ws, &fixture.root, false).await;
    let general = channel_named(&state, ws, "general-chat").await;

    let (status, body) = send(
        &app,
        "PUT",
        &format!("/api/v1/channels/{general}/privacy"),
        Some(&owner),
        Some(json!({ "private": true })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    import(&state, ws, &fixture.root, false).await;

    let kinds: Vec<(String, String)> = sqlx::query_as(
        "SELECT name, channel_type::text FROM channels WHERE workspace_id = $1 AND name LIKE 'general-chat%'",
    )
    .bind(ws)
    .fetch_all(&state.pool)
    .await
    .expect("channels");
    assert_eq!(
        kinds,
        vec![("general-chat".into(), "private".into())],
        "the run lands in the same channel and leaves it private"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn the_zip_slack_hands_you_imports_the_same_as_a_directory(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "import-zip", false).await;
    let ws = seed_workspace(&state, owner_id, "Imported").await;

    let fixture = Fixture::write();
    let archive = zip_of(&fixture.root);

    let slack = StubSlack::new();
    let mut source = ZipSource::open(&archive).expect("open the zip");
    let report = Import::open(&state, &slack, ws, false)
        .await
        .expect("the workspace exists")
        .run(&mut source)
        .await
        .expect("import runs");
    let _ = std::fs::remove_file(&archive);

    assert_eq!(report.channels_created, 2);
    assert_eq!(report.conversations_created, 1);
    assert_eq!(report.messages_imported, 8);
    assert_eq!(report.threads_resolved, 1);
    assert_eq!(report.files_imported, 1);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn an_export_without_private_channels_or_dms_says_so(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "import-partial", false).await;
    let ws = seed_workspace(&state, owner_id, "Imported").await;

    let fixture = Fixture::write();
    for listing in ["groups.json", "dms.json"] {
        std::fs::remove_file(fixture.root.join(listing)).expect("remove the listing");
    }

    let report = import(&state, ws, &fixture.root, false).await;

    assert_eq!(report.channels_created, 1, "only the public channel");
    assert_eq!(report.conversations_created, 0);
    for listing in ["groups.json", "dms.json", "mpims.json"] {
        assert!(
            report
                .skipped
                .iter()
                .any(|s| s.what == listing && s.why.contains("not in this export")),
            "{listing} is reported as absent rather than assumed empty: {:?}",
            report.skipped
        );
    }
}

#[test_macros::db_test(migrations = "../migrations")]
async fn an_imported_attachment_is_as_private_as_a_native_one(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "import-acl", false).await;
    let ws = seed_workspace(&state, owner_id, "Imported").await;
    let (outsider_id, _, outsider_token) =
        seed_and_login(&app, &state, "import-outsider", false).await;

    let fixture = Fixture::write();
    import(&state, ws, &fixture.root, false).await;

    let key: String = sqlx::query_scalar(
        "SELECT storage_key FROM files WHERE workspace_id = $1 AND filename = 'deploy.log'",
    )
    .bind(ws)
    .fetch_one(&state.pool)
    .await
    .expect("the imported attachment");

    let (status, _) = send(
        &app,
        "GET",
        &format!("/api/v1/files/download/{key}"),
        Some(&owner_token),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a member of the channel can read it"
    );

    let (status, _) = send(
        &app,
        "GET",
        &format!("/api/v1/files/download/{key}"),
        Some(&outsider_token),
        None,
    )
    .await;
    assert_ne!(
        status,
        StatusCode::OK,
        "somebody outside the workspace cannot, exactly as for a native upload"
    );
    let _ = outsider_id;
}

#[test_macros::db_test(migrations = "../migrations")]
async fn custom_emoji_come_from_the_api_because_the_export_has_none(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "import-emoji", false).await;
    let ws = seed_workspace(&state, owner_id, "Imported").await;

    let fixture = Fixture::write();
    let slack = StubSlack::with_emoji(&[
        ("shipit", "https://emoji.slack.test/shipit/1.png"),
        ("deployed", "alias:shipit"),
        ("orphan", "alias:nothing-here"),
        // Slack allows names ours does not, and one of ours is already taken by
        // a standard emoji.
        ("Party Parrot", "https://emoji.slack.test/parrot.gif"),
        ("tada", "https://emoji.slack.test/tada.png"),
    ]);
    let mut source = DirectorySource::new(&fixture.root);
    let report = Import::open(&state, &slack, ws, false)
        .await
        .expect("the workspace exists")
        .run(&mut source)
        .await
        .expect("import runs");

    let emoji = state.emoji_repo.list(ws).await.expect("emoji");
    let names: Vec<&str> = emoji.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["deployed", "shipit"],
        "the alias came across, the invalid name and the standard one did not"
    );
    assert_eq!(report.emoji_imported, 2);

    let shipit = emoji.iter().find(|e| e.name == "shipit").expect("shipit");
    let deployed = emoji.iter().find(|e| e.name == "deployed").expect("alias");
    assert_eq!(
        shipit.storage_key, deployed.storage_key,
        "an alias points at the same image rather than downloading it twice"
    );

    assert!(
        report
            .skipped
            .iter()
            .any(|s| s.what.contains("orphan") && s.why.contains("was not imported")),
        "an alias of an emoji nobody exported says so: {:?}",
        report.skipped
    );
    assert!(
        report
            .skipped
            .iter()
            .any(|s| s.what.contains("Party Parrot")),
        "and so does a name our rules reject: {:?}",
        report.skipped
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn an_emoji_json_in_the_export_is_used_instead_of_the_api(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "import-emoji-file", false).await;
    let ws = seed_workspace(&state, owner_id, "Imported").await;

    let fixture = Fixture::write();
    std::fs::write(
        fixture.root.join("emoji.json"),
        serde_json::to_vec(&json!({ "from-the-export": "https://emoji.slack.test/x.png" }))
            .expect("emoji json"),
    )
    .expect("write emoji.json");

    // The client would answer with something else; the export wins.
    let slack = StubSlack::with_emoji(&[("from-the-api", "https://emoji.slack.test/y.png")]);
    let mut source = DirectorySource::new(&fixture.root);
    Import::open(&state, &slack, ws, false)
        .await
        .expect("the workspace exists")
        .run(&mut source)
        .await
        .expect("import runs");

    let names: Vec<String> = state
        .emoji_repo
        .list(ws)
        .await
        .expect("emoji")
        .into_iter()
        .map(|e| e.name)
        .collect();
    assert_eq!(names, vec!["from-the-export"]);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn without_a_token_the_run_says_the_emoji_were_left_behind(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "import-emoji-none", false).await;
    let ws = seed_workspace(&state, owner_id, "Imported").await;

    let fixture = Fixture::write();
    let slack = OfflineSlack;
    let mut source = DirectorySource::new(&fixture.root);
    let report = Import::open(&state, &slack, ws, false)
        .await
        .expect("the workspace exists")
        .run(&mut source)
        .await
        .expect("import runs");

    assert_eq!(report.emoji_imported, 0);
    assert!(
        report
            .skipped
            .iter()
            .any(|s| s.what == "custom emoji" && s.why.contains("not fetched")),
        "the operator is told, rather than finding out from a message full of :shortcodes:: {:?}",
        report.skipped
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_run_with_a_token_picks_up_the_files_the_first_run_could_not(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "import-backfill", false).await;
    let ws = seed_workspace(&state, owner_id, "Imported").await;

    let fixture = Fixture::write();

    // The first run has no token: the messages land, the attachment does not.
    let offline = OfflineSlack;
    let mut source = DirectorySource::new(&fixture.root);
    let first = Import::open(&state, &offline, ws, false)
        .await
        .expect("the workspace exists")
        .run(&mut source)
        .await
        .expect("import runs");
    assert_eq!(first.files_imported, 0);

    let second = import(&state, ws, &fixture.root, false).await;

    assert_eq!(
        second.messages_imported, 0,
        "the messages were already here"
    );
    assert_eq!(
        second.files_imported, 1,
        "but the attachment was not, and running it again is the documented remedy"
    );

    let stored: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM files WHERE workspace_id = $1 AND filename = 'deploy.log'",
    )
    .bind(ws)
    .fetch_one(&state.pool)
    .await
    .expect("count files");
    assert_eq!(stored, 1);

    let third = import(&state, ws, &fixture.root, false).await;
    assert_eq!(third.files_imported, 0, "and a third run adds nothing");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn an_admin_uploads_an_export_and_the_worker_runs_it(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "import-ui-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Imported").await;

    let fixture = Fixture::write();
    let archive = zip_of(&fixture.root);
    let bytes = std::fs::read(&archive).expect("read the zip");
    let _ = std::fs::remove_file(&archive);

    let (status, queued) = send_multipart(
        &app,
        &format!("/api/v1/workspaces/{ws}/slack-imports"),
        &owner_token,
        &bytes,
        false,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{queued:?}");
    assert_eq!(queued["data"]["status"], "pending");
    assert!(
        queued["data"]["storage_key"].is_null(),
        "where the archive is kept is nobody's business but the worker's"
    );
    let run_id: Uuid = queued["data"]["id"]
        .as_str()
        .expect("id")
        .parse()
        .expect("uuid");

    let claimed = state
        .slack_import_repo
        .claim_next()
        .await
        .expect("claim")
        .expect("there is a job");
    assert_eq!(claimed.id, run_id);

    crate::slack_import::job::run(&state, claimed)
        .await
        .expect("the job runs");

    let (status, finished) = send(
        &app,
        "GET",
        &format!("/api/v1/slack-imports/{run_id}"),
        Some(&owner_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(finished["data"]["status"], "complete");
    assert_eq!(finished["data"]["report"]["messages_imported"], 8);
    assert_eq!(finished["data"]["report"]["channels_created"], 2);

    let channels: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM channels WHERE workspace_id = $1 AND name = 'general-chat'",
    )
    .bind(ws)
    .fetch_one(&state.pool)
    .await
    .expect("count channels");
    assert_eq!(channels, 1, "the history actually landed");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn an_export_can_make_the_workspace_it_lands_in(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (_owner_id, _, token) = seed_and_login(&app, &state, "import-new-ws", true).await;

    let fixture = Fixture::write();
    let archive = zip_of(&fixture.root);
    let bytes = std::fs::read(&archive).expect("read the zip");
    let _ = std::fs::remove_file(&archive);

    let (status, queued) = send_multipart_named(
        &app,
        "/api/v1/slack-imports",
        &token,
        &bytes,
        false,
        Some("Coding Craftsmen Guild"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{queued:?}");

    let ws: Uuid = queued["data"]["workspace_id"]
        .as_str()
        .expect("workspace")
        .parse()
        .expect("uuid");
    let name: String = sqlx::query_scalar("SELECT name FROM workspaces WHERE id = $1")
        .bind(ws)
        .fetch_one(&state.pool)
        .await
        .expect("the workspace was created");
    assert_eq!(name, "Coding Craftsmen Guild");

    let claimed = state
        .slack_import_repo
        .claim_next()
        .await
        .expect("claim")
        .expect("there is a job");
    crate::slack_import::job::run(&state, claimed)
        .await
        .expect("the job runs");

    let imported: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM channels WHERE workspace_id = $1 AND name IN ('general-chat', 'incident-2023')",
    )
    .bind(ws)
    .fetch_one(&state.pool)
    .await
    .expect("count channels");
    assert_eq!(
        imported, 2,
        "and the history landed in it, alongside the default channel a new workspace comes with"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_member_imports_into_their_own_workspace_but_not_into_a_new_one(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, token) = seed_and_login(&app, &state, "import-restricted", false).await;
    let ws = seed_workspace(&state, owner_id, "Already Here").await;

    let fixture = Fixture::write();
    let archive = zip_of(&fixture.root);
    let bytes = std::fs::read(&archive).expect("read the zip");
    let _ = std::fs::remove_file(&archive);

    let (status, body) = send_multipart_named(
        &app,
        "/api/v1/slack-imports",
        &token,
        &bytes,
        false,
        Some("Shadow Workspace"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body:?}");
    let made: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM workspaces WHERE name = 'Shadow Workspace'")
            .fetch_one(&state.pool)
            .await
            .expect("count");
    assert_eq!(made, 0);

    let (status, body) = send_multipart_named(
        &app,
        &format!("/api/v1/workspaces/{ws}/slack-imports"),
        &token,
        &bytes,
        false,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the workspace's own admin still imports into it: {body:?}"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn an_import_into_a_new_workspace_needs_a_name(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (_owner_id, _, token) = seed_and_login(&app, &state, "import-noname", true).await;

    let fixture = Fixture::write();
    let archive = zip_of(&fixture.root);
    let bytes = std::fs::read(&archive).expect("read the zip");
    let _ = std::fs::remove_file(&archive);

    let (status, _) =
        send_multipart_named(&app, "/api/v1/slack-imports", &token, &bytes, false, None).await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "the export does not carry the workspace's name, so somebody has to give one"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn only_a_workspace_admin_can_start_one(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "import-ui-owner", false).await;
    let ws = seed_workspace(&state, owner_id, "Imported").await;

    let (member_id, _, member_token) =
        seed_and_login(&app, &state, "import-ui-member", false).await;
    add_ws_member(&state, ws, member_id, "member").await;

    let (status, _) = send_multipart(
        &app,
        &format!("/api/v1/workspaces/{ws}/slack-imports"),
        &member_token,
        b"PK\x03\x04nonsense",
        false,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "an import writes history into every channel and creates accounts"
    );

    let (status, _) = send(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{ws}/slack-imports"),
        Some(&member_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "and so is reading the runs");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn something_that_is_not_a_zip_is_refused_before_it_becomes_a_job(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "import-ui-junk", false).await;
    let ws = seed_workspace(&state, owner_id, "Imported").await;

    let (status, _) = send_multipart(
        &app,
        &format!("/api/v1/workspaces/{ws}/slack-imports"),
        &owner_token,
        b"this is a text file",
        false,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    let queued: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM slack_imports WHERE workspace_id = $1")
            .bind(ws)
            .fetch_one(&state.pool)
            .await
            .expect("count runs");
    assert_eq!(queued, 0, "nothing was queued and nothing was stored");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_job_whose_archive_is_gone_fails_with_a_reason(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "import-ui-gone", false).await;
    let ws = seed_workspace(&state, owner_id, "Imported").await;

    let run = state
        .slack_import_repo
        .queue_run(
            ws,
            "nowhere.zip",
            "slack-imports/missing.zip",
            owner_id,
            false,
        )
        .await
        .expect("queue");

    let claimed = state
        .slack_import_repo
        .claim_next()
        .await
        .expect("claim")
        .expect("there is a job");
    let failure = crate::slack_import::job::run(&state, claimed)
        .await
        .expect_err("there is nothing to read");
    state
        .slack_import_repo
        .fail_run(run.id, &failure)
        .await
        .expect("record the failure");

    let (_, shown) = send(
        &app,
        "GET",
        &format!("/api/v1/slack-imports/{}", run.id),
        Some(&owner_token),
        None,
    )
    .await;
    assert_eq!(shown["data"]["status"], "failed");
    assert!(
        shown["data"]["error"]
            .as_str()
            .is_some_and(|e| e.contains("uploaded archive")),
        "the operator is told what went wrong: {shown:?}"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn running_it_twice_writes_nothing_the_second_time(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "import-twice", false).await;
    let ws = seed_workspace(&state, owner_id, "Imported").await;

    let fixture = Fixture::write();
    let first = import(&state, ws, &fixture.root, false).await;

    let count_messages = || async {
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM messages m JOIN channels c ON c.id = m.channel_id WHERE c.workspace_id = $1",
        )
        .bind(ws)
        .fetch_one(&state.pool)
        .await
        .expect("count messages")
    };
    let after_first = count_messages().await;

    let second = import(&state, ws, &fixture.root, false).await;

    assert_eq!(
        count_messages().await,
        after_first,
        "a re-run adds nothing: {} then {}",
        first.messages_imported,
        second.messages_imported
    );
    assert_eq!(second.messages_imported, 0);
    assert_eq!(second.messages_already_present, first.messages_imported);
    assert_eq!(
        second.users_created, 0,
        "the mapping survived the first run"
    );
    assert_eq!(second.channels_created, 0);

    let users: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM slack_users WHERE workspace_id = $1")
        .bind(ws)
        .fetch_one(&state.pool)
        .await
        .expect("count mappings");
    assert_eq!(users, 3);

    let conversations: i64 =
        sqlx::query_scalar(
            "SELECT COUNT(*) FROM channels WHERE workspace_id = $1 AND channel_type IN ('dm', 'group_dm')",
        )
            .bind(ws)
            .fetch_one(&state.pool)
            .await
            .expect("count conversations");
    assert_eq!(conversations, 1, "the DM was not opened a second time");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn an_interrupted_import_picks_up_where_it_stopped(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "import-resume", false).await;
    let ws = seed_workspace(&state, owner_id, "Imported").await;

    let fixture = Fixture::write();

    // Stands in for a run killed after the first pass: users and the channel are
    // mapped, no messages are in yet.
    let slack = OfflineSlack;
    let mut source = DirectorySource::new(&fixture.root);
    let partial = Import::open(&state, &slack, ws, false)
        .await
        .expect("the workspace exists");
    partial.run(&mut source).await.expect("first pass");
    sqlx::query("DELETE FROM messages WHERE channel_id IN (SELECT id FROM channels WHERE workspace_id = $1)")
        .bind(ws)
        .execute(&state.pool)
        .await
        .expect("drop what the interrupted run had written");
    sqlx::query(
        "DELETE FROM messages WHERE channel_id IN (SELECT id FROM channels WHERE workspace_id = $1 AND channel_type IN ('dm', 'group_dm'))",
    )
    .bind(ws)
    .execute(&state.pool)
    .await
    .expect("and what it had written in conversations");

    let resumed = import(&state, ws, &fixture.root, false).await;

    assert_eq!(resumed.users_created, 0, "the mapping is reused");
    assert_eq!(resumed.channels_created, 0);
    assert_eq!(resumed.messages_imported, 8, "the messages are written now");
    assert_eq!(resumed.threads_resolved, 1);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_dry_run_reports_and_writes_nothing(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "import-dry", false).await;
    let ws = seed_workspace(&state, owner_id, "Imported").await;

    let fixture = Fixture::write();
    let report = import(&state, ws, &fixture.root, true).await;

    assert_eq!(report.messages_imported, 8, "it says what it would do");
    assert_eq!(report.channels_created, 2);
    assert_eq!(report.conversations_created, 1);

    let imported: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM channels WHERE workspace_id = $1 AND name = 'general-chat'",
    )
    .bind(ws)
    .fetch_one(&state.pool)
    .await
    .expect("count channels");
    assert_eq!(imported, 0, "and writes none of it");

    let runs: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM slack_imports WHERE workspace_id = $1")
            .bind(ws)
            .fetch_one(&state.pool)
            .await
            .expect("count runs");
    assert_eq!(runs, 0, "not even a run record");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn an_unfetchable_file_is_reported_and_the_message_still_lands(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "import-nofiles", false).await;
    let ws = seed_workspace(&state, owner_id, "Imported").await;

    let fixture = Fixture::write();
    let slack = OfflineSlack;
    let mut source = DirectorySource::new(&fixture.root);
    let report = Import::open(&state, &slack, ws, false)
        .await
        .expect("the workspace exists")
        .run(&mut source)
        .await
        .expect("import runs");

    assert_eq!(report.files_imported, 0);
    assert_eq!(
        report.messages_imported, 8,
        "the message it hung off is kept"
    );
    assert!(
        report.skipped.iter().any(|s| s.what.contains("deploy.log")),
        "the operator is told which file: {:?}",
        report.skipped
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn guests_leavers_archives_and_reactions_look_as_they_did_in_slack(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "import-fidelity", false).await;
    let ws = seed_workspace(&state, owner_id, "Imported").await;

    let fixture = Fixture::write();
    let users = json!([
        { "id": "U1", "name": "ana", "profile": { "email": "ana@dev.local", "real_name": "Ana Marić" } },
        { "id": "U4", "name": "gina", "is_restricted": true,
          "profile": { "email": "gina@dev.local", "real_name": "Gina Guest" } },
        { "id": "U5", "name": "olga", "is_ultra_restricted": true,
          "profile": { "email": "olga@dev.local", "real_name": "Olga One" } },
        { "id": "U6", "name": "leo", "deleted": true,
          "profile": { "email": "leo@dev.local", "real_name": "Leo Left" } }
    ]);
    std::fs::write(
        fixture.root.join("users.json"),
        serde_json::to_vec(&users).expect("users json"),
    )
    .expect("write users");
    let channels = json!([
        { "id": "C1", "name": "general-chat", "members": ["U1"] },
        { "id": "C2", "name": "old-launch", "is_archived": true, "members": ["U1", "U4", "U6"] }
    ]);
    std::fs::write(
        fixture.root.join("channels.json"),
        serde_json::to_vec(&channels).expect("channels json"),
    )
    .expect("write channels");
    std::fs::create_dir_all(fixture.root.join("old-launch")).expect("archived directory");
    let day = json!([
        {
            "type": "message",
            "user": "U6",
            "text": "launched",
            "ts": "1690000000.000100",
            "reactions": [
                { "name": "+1::skin-tone-2", "users": ["U1"] },
                { "name": "face_with_rolling_eyes", "users": ["U4"] },
                { "name": "shipit", "users": ["U1"] },
                { "name": "not-a-thing", "users": ["U1"] }
            ]
        }
    ]);
    std::fs::write(
        fixture.root.join("old-launch").join("2023-07-22.json"),
        serde_json::to_vec(&day).expect("day json"),
    )
    .expect("write day");

    let slack = StubSlack::with_emoji(&[("shipit", "https://emoji.slack.test/shipit/1.png")]);
    let mut source = DirectorySource::new(&fixture.root);
    let report = Import::open(&state, &slack, ws, false)
        .await
        .expect("the workspace exists")
        .run(&mut source)
        .await
        .expect("import runs");

    assert_eq!(report.guests, 2, "both kinds of Slack guest");
    assert_eq!(report.users_suspended, 1, "the account that left");
    assert_eq!(report.channels_archived, 1);

    type Seat = (String, String, String, Option<String>, bool);
    let roles: Vec<Seat> = sqlx::query_as(
        "SELECT u.email, wm.role::text, u.status::text, wm.guest_kind::text,
                wm.guest_until IS NOT NULL
           FROM workspace_members wm
           JOIN users u ON u.id = wm.user_id
          WHERE wm.workspace_id = $1 AND u.email <> 'ana@dev.local' AND wm.user_id <> $2
          ORDER BY u.email",
    )
    .bind(ws)
    .bind(owner_id)
    .fetch_all(&state.pool)
    .await
    .expect("members");
    assert_eq!(
        roles,
        vec![
            (
                "gina@dev.local".into(),
                "guest".into(),
                "pending".into(),
                Some("multi".into()),
                false
            ),
            (
                "leo@dev.local".into(),
                "member".into(),
                "suspended".into(),
                None,
                false
            ),
            (
                "olga@dev.local".into(),
                "guest".into(),
                "pending".into(),
                Some("single".into()),
                false
            ),
        ],
        "a restricted user is a multi-channel guest, an ultra-restricted one a single-channel guest, with no end date"
    );

    let archived: Vec<(String, bool)> = sqlx::query_as(
        "SELECT name, is_archived FROM channels WHERE workspace_id = $1 AND name IN ('general-chat', 'old-launch') ORDER BY name",
    )
    .bind(ws)
    .fetch_all(&state.pool)
    .await
    .expect("channels");
    assert_eq!(
        archived,
        vec![("general-chat".into(), false), ("old-launch".into(), true)]
    );

    let launched: Uuid = sqlx::query_scalar(
        "SELECT m.id FROM messages m JOIN channels c ON c.id = m.channel_id
          WHERE c.workspace_id = $1 AND c.name = 'old-launch' AND m.content = 'launched'",
    )
    .bind(ws)
    .fetch_one(&state.pool)
    .await
    .expect("the archived channel keeps its history");
    let mut emoji: Vec<String> = state
        .message_repo
        .list_reactions(launched)
        .await
        .expect("reactions")
        .into_iter()
        .map(|r| r.emoji)
        .collect();
    emoji.sort();
    let mut expected = vec!["👍🏻", "🙄", ":shipit:", ":not-a-thing:"];
    expected.sort();
    assert_eq!(emoji, expected);
    assert!(
        report
            .skipped
            .iter()
            .any(|s| s.what == "reaction :not-a-thing:"),
        "an unknown reaction is named: {:?}",
        report.skipped
    );
    assert!(
        !report.skipped.iter().any(|s| s.what == "reaction :shipit:"),
        "a custom one is not"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_run_the_worker_lost_fails_and_can_be_started_again(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "import-stale", false).await;
    let ws = seed_workspace(&state, owner_id, "Imported").await;
    let (member_id, _, member_token) = seed_and_login(&app, &state, "import-stale-m", false).await;
    add_ws_member(&state, ws, member_id, "member").await;

    let fixture = Fixture::write();
    let archive = zip_of(&fixture.root);
    let bytes = std::fs::read(&archive).expect("read the zip");
    let _ = std::fs::remove_file(&archive);
    let key = format!("slack-imports/{ws}/{}.zip", Uuid::new_v4());
    state
        .file_storage
        .upload(&key, bytes, "application/zip")
        .await
        .expect("store the archive");

    let lost = state
        .slack_import_repo
        .queue_run(ws, "export.zip", &key, owner_id, false)
        .await
        .expect("queue");
    state
        .slack_import_repo
        .claim_next()
        .await
        .expect("claim")
        .expect("a job");
    let alive = state
        .slack_import_repo
        .queue_run(ws, "other.zip", "slack-imports/other.zip", owner_id, false)
        .await
        .expect("queue");
    state
        .slack_import_repo
        .claim_next()
        .await
        .expect("claim")
        .expect("a job");
    sqlx::query(
        "UPDATE slack_imports SET heartbeat_at = NOW() - interval '6 minutes' WHERE id = $1",
    )
    .bind(lost.id)
    .execute(&state.pool)
    .await
    .expect("the worker went away");

    let swept = state
        .slack_import_repo
        .fail_stale(chrono::Duration::minutes(5), "stopped")
        .await
        .expect("sweep");
    assert_eq!(swept, vec![lost.id], "only the run nobody is beating for");

    let (_, shown) = send(
        &app,
        "GET",
        &format!("/api/v1/slack-imports/{}", alive.id),
        Some(&owner_token),
        None,
    )
    .await;
    assert_eq!(shown["data"]["status"], "running");

    let (_, shown) = send(
        &app,
        "GET",
        &format!("/api/v1/slack-imports/{}", lost.id),
        Some(&owner_token),
        None,
    )
    .await;
    assert_eq!(shown["data"]["status"], "failed");
    assert_eq!(shown["data"]["retryable"], true);

    let retry = format!("/api/v1/workspaces/{ws}/slack-imports/{}/retry", lost.id);
    let (status, _) = send(&app, "POST", &retry, Some(&member_token), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, again) = send(&app, "POST", &retry, Some(&owner_token), None).await;
    assert_eq!(status, StatusCode::OK, "{again:?}");
    assert_eq!(again["data"]["status"], "pending");
    assert_eq!(again["data"]["retryable"], false);
    let (status, _) = send(&app, "POST", &retry, Some(&owner_token), None).await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "a queued run is not retried twice"
    );

    let claimed = state
        .slack_import_repo
        .claim_next()
        .await
        .expect("claim")
        .expect("the retried job");
    assert_eq!(claimed.id, lost.id);
    crate::slack_import::job::run(&state, claimed)
        .await
        .expect("the job runs");
    let (_, finished) = send(
        &app,
        "GET",
        &format!("/api/v1/slack-imports/{}", lost.id),
        Some(&owner_token),
        None,
    )
    .await;
    assert_eq!(finished["data"]["status"], "complete");
    assert_eq!(finished["data"]["report"]["messages_imported"], 8);
    assert!(
        !finished["data"]["archive_deleted_at"].is_null(),
        "a finished run says its export is gone: {finished:?}"
    );
    assert!(
        state.file_storage.download(&key).await.is_err(),
        "and it is"
    );
}

async fn channel_named(state: &Arc<AppState>, ws: Uuid, name: &str) -> Uuid {
    sqlx::query_scalar("SELECT id FROM channels WHERE workspace_id = $1 AND name = $2")
        .bind(ws)
        .bind(name)
        .fetch_one(&state.pool)
        .await
        .expect("the channel exists")
}

async fn user_with_email(state: &Arc<AppState>, email: &str) -> Uuid {
    sqlx::query_scalar("SELECT id FROM users WHERE email = $1")
        .bind(email)
        .fetch_one(&state.pool)
        .await
        .expect("the account exists")
}

async fn is_channel_member(state: &Arc<AppState>, channel_id: Uuid, user_id: Uuid) -> bool {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM channel_members WHERE channel_id = $1 AND user_id = $2)",
    )
    .bind(channel_id)
    .bind(user_id)
    .fetch_one(&state.pool)
    .await
    .expect("membership")
}

fn write_json(root: &std::path::Path, path: &str, value: &serde_json::Value) {
    if let Some(parent) = std::path::Path::new(path).parent() {
        std::fs::create_dir_all(root.join(parent)).expect("directory");
    }
    std::fs::write(root.join(path), serde_json::to_vec(value).expect("json")).expect("write");
}

async fn store_archive(state: &Arc<AppState>, ws: Uuid, root: &PathBuf) -> String {
    let archive = zip_of(root);
    let bytes = std::fs::read(&archive).expect("read the zip");
    let _ = std::fs::remove_file(&archive);
    let key = format!("slack-imports/{ws}/{}.zip", Uuid::new_v4());
    state
        .file_storage
        .upload(&key, bytes, "application/zip")
        .await
        .expect("store the archive");
    key
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_second_run_leaves_a_channel_with_the_members_an_admin_left_it(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "import-left", false).await;
    let ws = seed_workspace(&state, owner_id, "Imported").await;

    let fixture = Fixture::write();
    import(&state, ws, &fixture.root, false).await;
    let incident = channel_named(&state, ws, "incident-2023").await;
    let ivan = user_with_email(&state, "ivan@dev.local").await;
    assert!(is_channel_member(&state, incident, ivan).await);

    sqlx::query("DELETE FROM channel_members WHERE channel_id = $1 AND user_id = $2")
        .bind(incident)
        .bind(ivan)
        .execute(&state.pool)
        .await
        .expect("an admin takes Ivan out of the private channel");

    let second = import(&state, ws, &fixture.root, false).await;

    assert!(
        !is_channel_member(&state, incident, ivan).await,
        "the next run does not put him back"
    );
    assert_eq!(second.memberships, 0);
    assert_eq!(second.memberships_left_alone, 1);
    assert!(
        second
            .notes
            .iter()
            .any(|n| n.contains("#incident-2023") && n.contains("1 of its Slack members")),
        "the report says who was left out and why: {:?}",
        second.notes
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn someone_removed_from_the_workspace_joins_none_of_its_channels_on_the_next_run(
    pool: PgPool,
) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "import-removed", false).await;
    let ws = seed_workspace(&state, owner_id, "Imported").await;

    let fixture = Fixture::write();
    import(&state, ws, &fixture.root, false).await;
    let ivan = user_with_email(&state, "ivan@dev.local").await;
    {
        let mut conn = state.pool.acquire().await.expect("connection");
        state
            .workspace_service
            .repo()
            .remove_member_in(&mut conn, ws, ivan)
            .await
            .expect("an admin removes Ivan");
    }

    write_json(
        &fixture.root,
        "channels.json",
        &json!([
            { "id": "C1", "name": "general-chat", "members": ["U1", "U2"] },
            { "id": "C3", "name": "fresh-start", "members": ["U1", "U2"] }
        ]),
    );
    write_json(
        &fixture.root,
        "fresh-start/2023-11-20.json",
        &json!([{ "type": "message", "user": "U1", "text": "new here", "ts": "1700500000.000100" }]),
    );
    write_json(
        &fixture.root,
        "dms.json",
        &json!([
            { "id": "D01ANAIVAN", "members": ["U1", "U2"] },
            { "id": "D02ANAIVAN", "members": ["U1", "U2"] }
        ]),
    );
    write_json(
        &fixture.root,
        "D02ANAIVAN/2023-11-21.json",
        &json!([{ "type": "message", "user": "U2", "text": "before I left", "ts": "1700600000.000100" }]),
    );

    let second = import(&state, ws, &fixture.root, false).await;

    let joined: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM channel_members cm JOIN channels c ON c.id = cm.channel_id
          WHERE c.workspace_id = $1 AND cm.user_id = $2",
    )
    .bind(ws)
    .bind(ivan)
    .fetch_one(&state.pool)
    .await
    .expect("memberships");
    assert_eq!(joined, 0, "Ivan is in none of the workspace's channels");
    let in_workspace: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM workspace_members WHERE workspace_id = $1 AND user_id = $2)",
    )
    .bind(ws)
    .bind(ivan)
    .fetch_one(&state.pool)
    .await
    .expect("membership");
    assert!(!in_workspace, "nor in the workspace");
    assert_eq!(second.memberships_not_in_workspace, 4);
    assert!(
        second
            .notes
            .iter()
            .any(|n| n.contains("4 Slack memberships") && n.contains("no longer in this workspace")),
        "{:?}",
        second.notes
    );

    let fresh = channel_named(&state, ws, "fresh-start").await;
    let ana = user_with_email(&state, "ana@dev.local").await;
    assert!(
        is_channel_member(&state, fresh, ana).await,
        "a channel the run made still gets the members who are here"
    );

    state
        .workspace_service
        .repo()
        .add_member(
            ws,
            ivan,
            &crate::workspace::models::WorkspaceRole::Member,
            None,
        )
        .await
        .expect("Ivan comes back");
    let mut conn = state.pool.acquire().await.expect("connection");
    let restored =
        crate::workspace::repo::WorkspaceRepo::restore_conversations_in(&mut conn, ws, ivan)
            .await
            .expect("restore");
    assert_eq!(
        restored.len(),
        2,
        "both DMs are his again, the one imported while he was away included"
    );
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_channel_an_admin_restored_stays_open_after_the_next_run(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "import-restored", false).await;
    let ws = seed_workspace(&state, owner_id, "Imported").await;

    let fixture = Fixture::write();
    write_json(
        &fixture.root,
        "channels.json",
        &json!([
            { "id": "C1", "name": "general-chat", "members": ["U1", "U2"] },
            { "id": "C2", "name": "old-launch", "is_archived": true, "members": ["U1"] }
        ]),
    );
    let first = import(&state, ws, &fixture.root, false).await;
    assert_eq!(first.channels_archived, 1);
    let launch = channel_named(&state, ws, "old-launch").await;
    sqlx::query("UPDATE channels SET is_archived = FALSE WHERE id = $1")
        .bind(launch)
        .execute(&state.pool)
        .await
        .expect("an admin restores it");

    let second = import(&state, ws, &fixture.root, false).await;

    assert_eq!(second.channels_archived, 0);
    let archived: bool = sqlx::query_scalar("SELECT is_archived FROM channels WHERE id = $1")
        .bind(launch)
        .fetch_one(&state.pool)
        .await
        .expect("channel");
    assert!(!archived, "the restored channel stays open");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn starting_a_run_again_finishes_the_channels_it_made(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "import-finish", false).await;
    let ws = seed_workspace(&state, owner_id, "Imported").await;

    let fixture = Fixture::write();
    write_json(
        &fixture.root,
        "channels.json",
        &json!([{ "id": "C2", "name": "old-launch", "is_archived": true, "members": ["U1"] }]),
    );
    write_json(&fixture.root, "groups.json", &json!([]));
    let run = state
        .slack_import_repo
        .queue_run(
            ws,
            "export.zip",
            "slack-imports/elsewhere.zip",
            owner_id,
            false,
        )
        .await
        .expect("queue");

    let attempt = || async {
        let slack = StubSlack::new();
        let mut source = DirectorySource::new(&fixture.root);
        Import::open(&state, &slack, ws, false)
            .await
            .expect("the workspace exists")
            .reporting_into(run.id)
            .run(&mut source)
            .await
            .expect("import runs")
    };
    attempt().await;
    let launch = channel_named(&state, ws, "old-launch").await;
    let ana = user_with_email(&state, "ana@dev.local").await;
    sqlx::query("UPDATE channels SET is_archived = FALSE WHERE id = $1")
        .bind(launch)
        .execute(&state.pool)
        .await
        .expect("stands in for a run that stopped before archiving");
    sqlx::query("DELETE FROM channel_members WHERE channel_id = $1 AND user_id = $2")
        .bind(launch)
        .bind(ana)
        .execute(&state.pool)
        .await
        .expect("and before adding everybody");

    let again = attempt().await;

    assert_eq!(again.channels_created, 1, "the channel is this run's");
    assert_eq!(again.channels_archived, 1);
    assert!(is_channel_member(&state, launch, ana).await);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_failed_runs_export_is_deleted_after_the_limit_or_when_discarded(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, owner_token) = seed_and_login(&app, &state, "import-keep", false).await;
    let ws = seed_workspace(&state, owner_id, "Imported").await;
    let (member_id, _, member_token) = seed_and_login(&app, &state, "import-keep-m", false).await;
    add_ws_member(&state, ws, member_id, "member").await;

    let fixture = Fixture::write();
    let mut failed = Vec::new();
    for source in ["old.zip", "recent.zip"] {
        let key = store_archive(&state, ws, &fixture.root).await;
        let run = state
            .slack_import_repo
            .queue_run(ws, source, &key, owner_id, false)
            .await
            .expect("queue");
        state
            .slack_import_repo
            .claim_next()
            .await
            .expect("claim")
            .expect("a job");
        state
            .slack_import_repo
            .fail_run(run.id, "stopped")
            .await
            .expect("fail");
        failed.push((run.id, key));
    }
    let (old, old_key) = failed[0].clone();
    let (recent, recent_key) = failed[1].clone();
    sqlx::query("UPDATE slack_imports SET finished_at = NOW() - interval '8 days' WHERE id = $1")
        .bind(old)
        .execute(&state.pool)
        .await
        .expect("a week and a day ago");

    crate::slack_import::job::delete_kept_archives(&state).await;

    let shown = |id: Uuid| {
        let app = app.clone();
        let token = owner_token.clone();
        async move {
            send(
                &app,
                "GET",
                &format!("/api/v1/slack-imports/{id}"),
                Some(&token),
                None,
            )
            .await
            .1
        }
    };
    let gone = shown(old).await;
    assert_eq!(gone["data"]["retryable"], false);
    assert!(!gone["data"]["archive_deleted_at"].is_null(), "{gone:?}");
    assert!(state.file_storage.download(&old_key).await.is_err());
    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws}/slack-imports/{old}/retry"),
        Some(&owner_token),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "there is nothing to start again"
    );

    let kept = shown(recent).await;
    assert_eq!(
        kept["data"]["retryable"], true,
        "a recent failure keeps its export"
    );
    assert!(state.file_storage.download(&recent_key).await.is_ok());

    let discard = format!("/api/v1/workspaces/{ws}/slack-imports/{recent}/archive");
    let (status, _) = send(&app, "DELETE", &discard, Some(&member_token), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, discarded) = send(&app, "DELETE", &discard, Some(&owner_token), None).await;
    assert_eq!(status, StatusCode::OK, "{discarded:?}");
    assert_eq!(discarded["data"]["retryable"], false);
    assert!(!discarded["data"]["archive_deleted_at"].is_null());
    assert!(state.file_storage.download(&recent_key).await.is_err());
    let (status, _) = send(&app, "DELETE", &discard, Some(&owner_token), None).await;
    assert_eq!(status, StatusCode::CONFLICT);

    let audited: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_log WHERE action = 'slack_import.discarded' AND resource_id = $1",
    )
    .bind(recent)
    .fetch_one(&state.pool)
    .await
    .expect("audit");
    assert_eq!(audited, 1);
}

#[test_macros::db_test(migrations = "../migrations")]
async fn a_retry_does_not_write_back_what_an_erased_account_wrote(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "import-erased", false).await;
    let ws = seed_workspace(&state, owner_id, "Imported").await;
    let (_, _, instance_admin) = seed_and_login(&app, &state, "import-erased-i", true).await;

    let fixture = Fixture::write();
    import(&state, ws, &fixture.root, false).await;
    let ivan = user_with_email(&state, "ivan@dev.local").await;
    let (status, _) = send(
        &app,
        "DELETE",
        &format!("/api/v1/admin/users/{ivan}/data"),
        Some(&instance_admin),
        Some(json!({ "hard_delete": true })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let again = import(&state, ws, &fixture.root, false).await;

    let written: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM messages WHERE user_id = $1")
        .bind(ivan)
        .fetch_one(&state.pool)
        .await
        .expect("count");
    assert_eq!(written, 0, "nothing Ivan wrote comes back");
    assert_eq!(again.messages_imported, 0);
    assert_eq!(again.messages_by_erased, 4);
    assert!(
        again
            .notes
            .iter()
            .any(|n| n.contains("4 messages") && n.contains("erased")),
        "{:?}",
        again.notes
    );
}

async fn imported_activity(state: &Arc<AppState>, ws: Uuid) -> (i64, i64, i64, i64, i64) {
    sqlx::query_as(
        "SELECT COALESCE(SUM(public_messages), 0)::bigint, COALESCE(SUM(private_messages), 0)::bigint,
                COALESCE(SUM(direct_messages), 0)::bigint, COALESCE(SUM(files), 0)::bigint,
                COUNT(DISTINCT day)
           FROM member_daily_activity WHERE workspace_id = $1",
    )
    .bind(ws)
    .fetch_one(&state.pool)
    .await
    .expect("activity")
}

#[test_macros::db_test(migrations = "../migrations")]
async fn imported_history_is_counted_once_and_a_leaver_is_not_a_member(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "import-counted", false).await;
    let before = seed_workspace(&state, owner_id, "Before the backfill").await;
    let after = seed_workspace(&state, owner_id, "After the backfill").await;
    let fixture = Fixture::write();
    let expected = (6, 1, 2, 1, 3);

    import(&state, before, &fixture.root, false).await;
    assert_eq!(
        imported_activity(&state, before).await,
        (0, 0, 0, 0, 0),
        "the backfill has not run, so it is the one to count this"
    );
    assert!(state.analytics_repo.backfill().await.expect("backfill"));
    assert_eq!(imported_activity(&state, before).await, expected);

    import(&state, after, &fixture.root, false).await;
    assert_eq!(imported_activity(&state, after).await, expected);
    import(&state, after, &fixture.root, false).await;
    assert_eq!(
        imported_activity(&state, after).await,
        expected,
        "a second run counts nothing twice"
    );
    assert_eq!(imported_activity(&state, before).await, expected);

    let channel: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(a.messages), 0)::bigint FROM channel_member_activity a
           JOIN channels c ON c.id = a.channel_id WHERE c.workspace_id = $1",
    )
    .bind(after)
    .fetch_one(&state.pool)
    .await
    .expect("channel activity");
    assert_eq!(
        channel, 7,
        "public and private messages count for their channels"
    );

    sqlx::query("UPDATE users SET status = 'active' WHERE email = 'ana@dev.local'")
        .execute(&state.pool)
        .await
        .expect("Ana claims her account");
    let from = chrono::NaiveDate::from_ymd_opt(2023, 11, 1).expect("date");
    let to = chrono::Utc::now().date_naive();
    let ana = user_with_email(&state, "ana@dev.local").await;
    let mut members: Vec<Uuid> = state
        .analytics_repo
        .members(after, from, to, true)
        .await
        .expect("members")
        .into_iter()
        .map(|m| m.user_id)
        .collect();
    members.sort();
    let mut active = vec![owner_id, ana];
    active.sort();
    assert_eq!(
        members, active,
        "the suspended leaver and the unclaimed account are not members"
    );
    let today = state
        .analytics_repo
        .daily(after, to, to, true)
        .await
        .expect("daily");
    assert_eq!(today[0].members, 2);
    let active = state
        .analytics_repo
        .active_between(after, from, to, true)
        .await
        .expect("active");
    assert_eq!(
        active, 1,
        "only Ana, of the three who wrote, counts as an active member"
    );
    let imported_days = state
        .analytics_repo
        .daily(after, from, to, true)
        .await
        .expect("daily");
    let messages: i64 = imported_days
        .iter()
        .map(|d| d.public_messages + d.private_messages + d.direct_messages)
        .sum();
    assert_eq!(messages, 9, "while everything they wrote still counts");
}

#[test_macros::db_test(migrations = "../migrations")]
async fn an_integrations_blocks_and_attachments_come_over_under_its_name(pool: PgPool) {
    let (app, state) = app_and_state(pool).await;
    let (owner_id, _, _) = seed_and_login(&app, &state, "import-blocks", false).await;
    let ws = seed_workspace(&state, owner_id, "Imported blocks").await;
    let fixture = Fixture::write();
    let day = json!([
        {
            "type": "message",
            "subtype": "bot_message",
            "bot_id": "B1",
            "username": "GitHub",
            "text": "Build passed",
            "ts": "1700300000.000100",
            "blocks": [
                { "type": "header", "text": { "type": "plain_text", "text": "Build passed" } },
                { "type": "section", "text": { "type": "mrkdwn", "text": "*main* by <@U1>" } }
            ]
        },
        {
            "type": "message",
            "bot_id": "B2",
            "user": "U9BOT",
            "text": "",
            "ts": "1700300100.000100",
            "bot_profile": { "name": "Jenkins", "icons": { "image_48": "https://avatars.slack-edge.com/jenkins_48.png" } },
            "attachments": [{ "color": "good", "text": "api-deploy #42 Success" }]
        },
        {
            "type": "message",
            "subtype": "bot_message",
            "bot_id": "B3",
            "text": "a layout from the future",
            "ts": "1700300200.000100",
            "blocks": [{ "type": "rich_text", "elements": [] }]
        }
    ]);
    std::fs::write(
        fixture.root.join("general-chat").join("2023-11-18.json"),
        serde_json::to_vec_pretty(&day).expect("day json"),
    )
    .expect("write day");

    let report = import(&state, ws, &fixture.root, false).await;
    assert_eq!(
        report.messages_imported, 10,
        "the fixture's eight and the two integrations whose layout is known"
    );
    assert!(
        report
            .skipped
            .iter()
            .any(|s| s.what == "message 1700300200.000100" && s.why.contains("integration")),
        "a layout this app does not know keeps the old reason: {:?}",
        report.skipped
    );

    let rows: Vec<(Uuid, String, serde_json::Value)> = sqlx::query_as(
        "SELECT m.user_id, m.content, m.metadata FROM messages m
           JOIN channels c ON c.id = m.channel_id
          WHERE c.workspace_id = $1 AND m.metadata ? 'bot'
          ORDER BY m.created_at",
    )
    .bind(ws)
    .fetch_all(&state.pool)
    .await
    .expect("integration messages");
    assert_eq!(rows.len(), 2, "{rows:?}");

    let (author, content, metadata) = &rows[0];
    assert_eq!(*author, owner_id, "posted under the owner, as a hook is");
    assert_eq!(content, "Build passed");
    assert_eq!(metadata["bot"]["name"], "GitHub");
    assert_eq!(metadata["blocks"][0]["type"], "header");
    let ana = user_with_email(&state, "ana@dev.local").await;
    assert_eq!(
        metadata["blocks"][1]["text"]["text"],
        format!("**main** by @[Ana Marić]({ana})")
    );

    let (_, content, metadata) = &rows[1];
    assert_eq!(
        content, "api-deploy #42 Success",
        "flattened from the attachment"
    );
    assert_eq!(metadata["bot"]["name"], "Jenkins");
    assert_eq!(
        metadata["bot"]["icon_url"],
        "https://avatars.slack-edge.com/jenkins_48.png"
    );
    assert_eq!(metadata["legacy_attachments"][0]["color"], "#2eb886");
}
