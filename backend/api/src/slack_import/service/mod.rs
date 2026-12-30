use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use chrono::{DateTime, Utc};
use uuid::Uuid;

use shared_common::errors::{AppError, AppResult};

use crate::state::AppState;
use crate::workspace::models::ChannelType;
use crate::workspace::repo::WorkspaceRepo;

use super::files::SlackClient;
use super::models::*;
use super::source::{read_json, ExportSource};

mod channels;
mod emoji;
mod messages;
mod users;

/// The channel a Slack conversation landed in. Public and private channels,
/// DMs and group DMs are all channels here; the last two are just the kind
/// nobody can browse.
pub(crate) type Target = Uuid;

/// Users are matched by email, and by nothing else. A Slack handle is not an
/// identity: two people can carry the same one across workspaces, and matching
/// on it would attribute somebody's history to a stranger.
pub struct Import<'a> {
    pub(crate) state: &'a Arc<AppState>,
    pub(crate) workspaces: WorkspaceRepo,
    pub(crate) slack: &'a dyn SlackClient,
    pub(crate) workspace_id: Uuid,
    /// Imported channels are created by the workspace owner: Slack's creator may
    /// have no account here, and `channels.created_by` has to point at somebody.
    pub(crate) owner_id: Uuid,
    pub(crate) dry_run: bool,
    /// Slack user id → (our user id, the name to render in a mention).
    pub(crate) users: HashMap<String, (Uuid, String)>,
    pub(crate) channels: HashMap<String, Uuid>,
    pub(crate) created_channels: HashSet<Uuid>,
    pub(crate) members: HashSet<Uuid>,
    pub(crate) erased: HashSet<Uuid>,
    pub(crate) archived: Vec<Uuid>,
    pub(crate) custom_emoji: HashSet<String>,
    pub(crate) unknown_reactions: HashSet<String>,
    pub(crate) report: ImportReport,
    /// Set when the run was queued from the app: the row already exists, and the
    /// import writes its progress into it rather than opening a second one.
    run_id: Option<Uuid>,
}

impl<'a> Import<'a> {
    /// Fallible and async because the workspace has to exist before there is an
    /// import to speak of: the alternative is a struct that is invalid between
    /// construction and the first line of `run`.
    pub async fn open(
        state: &'a Arc<AppState>,
        slack: &'a dyn SlackClient,
        workspace_id: Uuid,
        dry_run: bool,
    ) -> AppResult<Self> {
        let owner_id = state
            .workspace_service
            .find_workspace(workspace_id)
            .await?
            .ok_or_else(|| AppError::NotFound("No such workspace".into()))?
            .owner_id;

        Ok(Self {
            state,
            workspaces: WorkspaceRepo::new(state.pool.clone()),
            slack,
            workspace_id,
            owner_id,
            dry_run,
            users: HashMap::new(),
            channels: HashMap::new(),
            created_channels: HashSet::new(),
            members: HashSet::new(),
            erased: HashSet::new(),
            archived: Vec::new(),
            custom_emoji: HashSet::new(),
            unknown_reactions: HashSet::new(),
            report: ImportReport::default(),
            run_id: None,
        })
    }

    /// Reports into a row somebody else opened — the queued path, where the run
    /// was recorded when the archive was uploaded.
    pub fn reporting_into(mut self, run_id: Uuid) -> Self {
        self.run_id = Some(run_id);
        self
    }

    pub async fn run(mut self, source: &mut dyn ExportSource) -> AppResult<ImportReport> {
        if self.run_id.is_none() && !self.dry_run {
            self.run_id = Some(
                self.state
                    .slack_import_repo
                    .start_run(self.workspace_id, source.label(), self.dry_run)
                    .await?,
            );
        }

        self.check_manifest(source);
        self.load_existing_mappings().await?;
        self.import_users(source).await?;
        self.publish_progress().await;

        self.import_custom_emoji(source).await?;
        self.load_custom_emoji().await?;
        self.publish_progress().await;

        let mut targets = Vec::new();
        targets.extend(
            self.import_channels(source, "channels.json", &ChannelType::Public)
                .await?,
        );
        targets.extend(
            self.import_channels(source, "groups.json", &ChannelType::Private)
                .await?,
        );
        targets.extend(self.import_conversations(source, "dms.json").await?);
        targets.extend(self.import_conversations(source, "mpims.json").await?);

        self.publish_progress().await;

        self.import_messages(source, &targets).await?;
        self.archive_channels().await?;
        self.note_what_was_left_out();
        if !self.dry_run {
            self.state
                .analytics_repo
                .count_imported(self.workspace_id)
                .await?;
        }

        if let Some(run_id) = self.run_id {
            let report = serde_json::to_value(&self.report).unwrap_or_default();
            self.state
                .slack_import_repo
                .finish_run(run_id, &report)
                .await?;
        }

        Ok(self.report)
    }

    /// What the archive says about itself, checked against what is in it. Slack's
    /// checksum is an undocumented aggregate, so this verifies the two things it
    /// states plainly — how many files and how many bytes — which is what catches
    /// a truncated download before an hour of work goes into it.
    fn check_manifest(&mut self, source: &mut dyn ExportSource) {
        if !source.has(".slack-manifest.json") {
            return;
        }
        let manifest: SlackManifest = match read_json(source, ".slack-manifest.json") {
            Ok(manifest) => manifest,
            Err(e) => {
                self.report.skip(".slack-manifest.json", e.to_string());
                return;
            }
        };

        let entries = source.entries();
        let files = entries.len();
        let bytes: u64 = entries.iter().map(|(_, size)| size).sum();

        if let Some(claimed) = manifest.metadata.file_count {
            if claimed != files {
                self.report.skip(
                    ".slack-manifest.json",
                    format!("says {claimed} files, the archive holds {files}"),
                );
            }
        }
        if let Some(claimed) = manifest.metadata.total_bytes {
            if claimed != bytes {
                self.report.skip(
                    ".slack-manifest.json",
                    format!("says {claimed} bytes, the archive holds {bytes}"),
                );
            }
        }

        let kind = manifest
            .metadata
            .export_type
            .unwrap_or_else(|| "unknown type".into());
        let when = manifest.metadata.created_at_iso.unwrap_or_default();
        self.report
            .note(format!("{kind} export of {files} files, taken {when}"));
        if kind.contains("NON_COMPLIANCE") {
            // Worth saying before somebody concludes the import lost their
            // messages: this kind of export never had them.
            self.report.note(
                "a non-compliance export carries public channels only — no DMs, no private channels"
                    .to_string(),
            );
        }
    }

    /// The counts so far, for whoever is watching the run in the app. Best
    /// effort: an import that cannot write its progress should still finish the
    /// import.
    pub(crate) async fn publish_progress(&self) {
        let Some(run_id) = self.run_id else {
            return;
        };
        let report = serde_json::to_value(&self.report).unwrap_or_default();
        if let Err(e) = self
            .state
            .slack_import_repo
            .record_progress(run_id, &report)
            .await
        {
            tracing::warn!("import: failed to record progress: {e}");
        }
    }

    /// A resumed run starts from what the last one wrote down, not from zero.
    async fn load_custom_emoji(&mut self) -> AppResult<()> {
        let existing = self.state.emoji_repo.list(self.workspace_id).await?;
        self.custom_emoji
            .extend(existing.into_iter().map(|emoji| emoji.name));
        Ok(())
    }

    async fn load_existing_mappings(&mut self) -> AppResult<()> {
        let repo = &self.state.slack_import_repo;
        for mapping in repo.user_mappings(self.workspace_id).await? {
            if mapping.erased {
                self.erased.insert(mapping.user_id);
            }
            self.users
                .insert(mapping.slack_user_id, (mapping.user_id, mapping.name));
        }

        for mapping in repo.channel_mappings(self.workspace_id).await? {
            self.channels
                .insert(mapping.slack_channel_id, mapping.channel_id);
            if mapping.created_by_run.is_some() && mapping.created_by_run == self.run_id {
                self.created_channels.insert(mapping.channel_id);
            }
        }

        self.members
            .extend(repo.workspace_member_ids(self.workspace_id).await?);

        Ok(())
    }

    fn note_what_was_left_out(&mut self) {
        let gone = self.report.memberships_not_in_workspace;
        if gone > 0 {
            let (memberships, belong, they) = if gone == 1 {
                ("membership", "belongs", "it was")
            } else {
                ("memberships", "belong", "they were")
            };
            self.report.note(format!(
                "{gone} Slack {memberships} {belong} to people who are no longer in this workspace, so {they} not added"
            ));
        }
        let erased = self.report.messages_by_erased;
        if erased > 0 {
            let (messages, were, they) = if erased == 1 {
                ("message", "was", "it was")
            } else {
                ("messages", "were", "they were")
            };
            self.report.note(format!(
                "{erased} {messages} {were} written by accounts that have since been erased, so {they} not imported again"
            ));
        }
    }
}

/// `slack_ts` is a `VARCHAR(32)`, and an attachment's key is the message's plus
/// a suffix. Building it to fit is cheaper than discovering the limit from a
/// failed insert halfway through somebody's migration.
pub fn attachment_slack_ts(message_ts: &str, index: usize) -> String {
    const LIMIT: usize = 32;
    let suffix = format!("-f{index}");
    let room = LIMIT.saturating_sub(suffix.len());
    let base: String = message_ts.chars().take(room).collect();
    format!("{base}{suffix}")
}

/// Stands in for a storage key during a dry run, where nothing is uploaded but
/// the alias pass still has to know which names were seen.
const DRY_RUN_KEY: &str = "";

/// What a chat attachment ever is, and what an import is allowed to pull into
/// this instance's storage in one go.
const MAX_ATTACHMENT_BYTES: usize = 100 * 1024 * 1024;

/// Slack serves emoji as images and names the file; the URL is the only hint at
/// what kind, and png is what the overwhelming majority are.
fn content_type_for(url: &str) -> &'static str {
    let path = url.split('?').next().unwrap_or(url).to_lowercase();
    if path.ends_with(".gif") {
        "image/gif"
    } else if path.ends_with(".webp") {
        "image/webp"
    } else if path.ends_with(".jpg") || path.ends_with(".jpeg") {
        "image/jpeg"
    } else {
        "image/png"
    }
}

/// Slack allows names our channel rules do not; the alternative to rewriting
/// them is refusing to import the channel at all.
pub fn sanitise_channel_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            'a'..='z' | '0'..='9' | '-' | '_' => c,
            'A'..='Z' => c.to_ascii_lowercase(),
            _ => '-',
        })
        .collect();
    let trimmed = cleaned.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "imported".to_string()
    } else {
        trimmed.chars().take(80).collect()
    }
}

/// Slack's `ts` is seconds with a microsecond fraction: `1700000000.001200`.
pub fn parse_ts(ts: &str) -> Option<DateTime<Utc>> {
    let (seconds, fraction) = ts.split_once('.').unwrap_or((ts, "0"));
    let seconds: i64 = seconds.parse().ok()?;
    if !fraction.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    // Padded to microseconds by character, not by byte: a tampered export should
    // come back as "unreadable", not as a panic on a character boundary.
    let micros: u32 = fraction
        .chars()
        .chain(std::iter::repeat('0'))
        .take(6)
        .collect::<String>()
        .parse()
        .ok()?;
    DateTime::from_timestamp(seconds, micros * 1_000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slack_timestamp_keeps_its_moment() {
        let at = parse_ts("1700000000.001200").expect("parses");
        assert_eq!(at.timestamp(), 1_700_000_000);
        assert_eq!(at.timestamp_subsec_millis(), 1);
        assert!(parse_ts("not-a-ts").is_none());
        assert!(
            parse_ts("1700000000").is_some(),
            "a whole second is a ts too"
        );
    }

    #[test]
    fn channel_names_are_rewritten_rather_than_refused() {
        assert_eq!(sanitise_channel_name("General Chat"), "general-chat");
        assert_eq!(sanitise_channel_name("#ops"), "ops");
        assert_eq!(sanitise_channel_name("---"), "imported");
        assert_eq!(sanitise_channel_name("naručivanje"), "naru-ivanje");
    }

    #[test]
    fn an_attachment_key_fits_the_column_it_goes_in() {
        assert_eq!(
            attachment_slack_ts("1700000100.000100", 3),
            "1700000100.000100-f3"
        );
        for index in [0, 9, 99_999] {
            let key = attachment_slack_ts("1700000100.000100", index);
            assert!(key.len() <= 32, "{key} is {} characters", key.len());
        }
        let long = attachment_slack_ts(&"9".repeat(40), 7);
        assert!(long.len() <= 32, "even a ts nobody should send fits");
        assert!(long.ends_with("-f7"), "and keeps what makes it unique");
    }

    #[test]
    fn an_unreadable_timestamp_is_none_rather_than_a_panic() {
        assert!(parse_ts("1700000000.00Đ100").is_none());
        assert!(parse_ts("1700000000.").is_some());
    }
}
