use chrono::{DateTime, Utc};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use super::models::ScheduledMessage;

#[derive(Clone)]
pub struct ScheduledRepo {
    pool: PgPool,
}

pub struct NewScheduledMessage<'a> {
    pub workspace_id: Uuid,
    pub user_id: Uuid,
    pub channel_id: Uuid,
    pub content: &'a str,
    pub send_at: DateTime<Utc>,
    pub attachment_ids: &'a [Uuid],
    pub thread_parent_id: Option<Uuid>,
    pub also_in_channel: bool,
}

impl ScheduledRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub async fn create(&self, msg: NewScheduledMessage<'_>) -> sqlx::Result<ScheduledMessage> {
        sqlx::query_as!(
            ScheduledMessage,
            r"
            INSERT INTO scheduled_messages (workspace_id, user_id, channel_id, content, send_at, attachment_ids, thread_parent_id, also_in_channel)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
            RETURNING id, workspace_id, user_id, channel_id, content, send_at, sent_at, canceled_at, failure, created_at, attachment_ids, thread_parent_id, also_in_channel
            ",
            msg.workspace_id,
            msg.user_id,
            msg.channel_id,
            msg.content,
            msg.send_at,
            msg.attachment_ids,
            msg.thread_parent_id,
            msg.also_in_channel
        )
        .fetch_one(&self.pool)
        .await
    }

    pub async fn find_by_id(&self, id: Uuid) -> sqlx::Result<Option<ScheduledMessage>> {
        sqlx::query_as!(
            ScheduledMessage,
            "SELECT id, workspace_id, user_id, channel_id, content, send_at, sent_at, canceled_at, failure, created_at, attachment_ids, thread_parent_id, also_in_channel FROM scheduled_messages WHERE id = $1",
            id
        )
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn list_pending_for_user(
        &self,
        workspace_id: Uuid,
        user_id: Uuid,
    ) -> sqlx::Result<Vec<ScheduledMessage>> {
        sqlx::query_as!(
            ScheduledMessage,
            r"
            SELECT id, workspace_id, user_id, channel_id, content, send_at, sent_at, canceled_at, failure, created_at, attachment_ids, thread_parent_id, also_in_channel FROM scheduled_messages
            WHERE workspace_id = $1 AND user_id = $2 AND canceled_at IS NULL
              AND (sent_at IS NULL OR failure IS NOT NULL)
            ORDER BY send_at
            ",
            workspace_id,
            user_id
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn reschedule_in(
        &self,
        conn: &mut PgConnection,
        id: Uuid,
        send_at: DateTime<Utc>,
    ) -> sqlx::Result<Option<ScheduledMessage>> {
        sqlx::query_as!(
            ScheduledMessage,
            "UPDATE scheduled_messages SET send_at = $2, sent_at = NULL, failure = NULL \
              WHERE id = $1 AND canceled_at IS NULL AND (sent_at IS NULL OR failure IS NOT NULL) \
              RETURNING id, workspace_id, user_id, channel_id, content, send_at, sent_at, canceled_at, failure, created_at, attachment_ids, thread_parent_id, also_in_channel",
            id,
            send_at
        )
        .fetch_optional(conn)
        .await
    }

    pub async fn cancel_in(&self, conn: &mut PgConnection, id: Uuid) -> sqlx::Result<bool> {
        let result = sqlx::query!(
            "UPDATE scheduled_messages SET canceled_at = NOW() \
              WHERE id = $1 AND canceled_at IS NULL AND (sent_at IS NULL OR failure IS NOT NULL)",
            id
        )
        .execute(conn)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    pub async fn due(&self) -> sqlx::Result<Vec<ScheduledMessage>> {
        sqlx::query_as!(
            ScheduledMessage,
            "SELECT id, workspace_id, user_id, channel_id, content, send_at, sent_at, canceled_at, failure, created_at, attachment_ids, thread_parent_id, also_in_channel \
               FROM scheduled_messages \
              WHERE sent_at IS NULL AND canceled_at IS NULL AND send_at <= NOW() \
              ORDER BY send_at LIMIT 100"
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn complete_in(
        &self,
        conn: &mut PgConnection,
        scheduled: &ScheduledMessage,
        accept_failed: bool,
    ) -> sqlx::Result<bool> {
        let result = sqlx::query!(
            "UPDATE scheduled_messages SET sent_at = NOW(), failure = NULL \
              WHERE id = $1 AND send_at = $2 AND canceled_at IS NULL \
                AND (sent_at IS NULL OR ($3 AND failure IS NOT NULL))",
            scheduled.id,
            scheduled.send_at,
            accept_failed
        )
        .execute(conn)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    /// Losing access to a channel should not leave a message queued for it. The
    /// delivery-time check is the backstop; this is so the author is told now
    /// rather than at send time, when they may have forgotten writing it.
    pub async fn cancel_pending_for_channel(
        &self,
        channel_id: Uuid,
        user_id: Uuid,
    ) -> sqlx::Result<u64> {
        let result = sqlx::query!(
            "UPDATE scheduled_messages SET canceled_at = NOW() \
              WHERE channel_id = $1 AND user_id = $2 \
                AND sent_at IS NULL AND canceled_at IS NULL",
            channel_id,
            user_id
        )
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected())
    }

    pub async fn cancel_pending_for_workspace(
        &self,
        workspace_id: Uuid,
        user_id: Uuid,
    ) -> sqlx::Result<u64> {
        let result = sqlx::query!(
            "UPDATE scheduled_messages SET canceled_at = NOW() \
              WHERE workspace_id = $1 AND user_id = $2 \
                AND sent_at IS NULL AND canceled_at IS NULL",
            workspace_id,
            user_id
        )
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected())
    }

    pub async fn record_failure(
        &self,
        scheduled: &ScheduledMessage,
        failure: &str,
        accept_failed: bool,
    ) -> sqlx::Result<bool> {
        let result = sqlx::query!(
            "UPDATE scheduled_messages SET sent_at = NOW(), failure = $3 \
              WHERE id = $1 AND send_at = $2 AND canceled_at IS NULL \
                AND (sent_at IS NULL OR ($4 AND failure IS NOT NULL))",
            scheduled.id,
            scheduled.send_at,
            failure,
            accept_failed
        )
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected() == 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_tests::common::wait_until_blocked;

    async fn insert(pool: &PgPool, sql: &'static str, parent: Option<Uuid>) -> Uuid {
        sqlx::query_scalar(sql)
            .bind(parent)
            .fetch_one(pool)
            .await
            .expect("insert")
    }

    async fn queued(pool: &PgPool) -> (ScheduledRepo, ScheduledMessage) {
        let user_id = insert(
            pool,
            "INSERT INTO users (email, status) \
             VALUES (COALESCE($1::uuid, gen_random_uuid()) || '@test.local', 'active') RETURNING id",
            None,
        )
        .await;
        let workspace_id = insert(
            pool,
            "INSERT INTO workspaces (name, slug, owner_id) VALUES ('Queue', 'queue', $1) RETURNING id",
            Some(user_id),
        )
        .await;
        let channel_id = insert(
            pool,
            "INSERT INTO channels (workspace_id, name, channel_type, created_by) \
             SELECT id, 'main', 'public', owner_id FROM workspaces WHERE id = $1 RETURNING id",
            Some(workspace_id),
        )
        .await;
        let repo = ScheduledRepo::new(pool.clone());
        let row = repo
            .create(NewScheduledMessage {
                workspace_id,
                user_id,
                channel_id,
                content: "queued",
                send_at: Utc::now() - chrono::Duration::seconds(5),
                attachment_ids: &[],
                thread_parent_id: None,
                also_in_channel: false,
            })
            .await
            .expect("queue");
        (repo, row)
    }

    async fn complete(
        pool: &PgPool,
        repo: &ScheduledRepo,
        row: &ScheduledMessage,
        accept_failed: bool,
    ) -> bool {
        let mut conn = pool.acquire().await.expect("connection");
        repo.complete_in(&mut conn, row, accept_failed)
            .await
            .expect("complete")
    }

    async fn stored(repo: &ScheduledRepo, id: Uuid) -> ScheduledMessage {
        repo.find_by_id(id).await.expect("find").expect("row")
    }

    #[test_macros::db_test(migrations = "../migrations")]
    async fn a_second_completion_waits_for_the_first_and_loses(pool: PgPool) {
        let (repo, row) = queued(&pool).await;
        let mut tx = pool.begin().await.expect("begin");
        assert!(repo.complete_in(&mut tx, &row, false).await.expect("first"));
        let commit = async {
            wait_until_blocked(&pool, 1).await;
            tx.commit().await.expect("commit");
        };
        let (second, ()) = tokio::join!(complete(&pool, &repo, &row, false), commit);
        assert!(!second);
        assert!(repo.due().await.expect("due").is_empty());
    }

    #[test_macros::db_test(migrations = "../migrations")]
    async fn a_second_completion_wins_when_the_first_rolls_back(pool: PgPool) {
        let (repo, row) = queued(&pool).await;
        let mut tx = pool.begin().await.expect("begin");
        assert!(repo.complete_in(&mut tx, &row, false).await.expect("first"));
        assert_eq!(
            repo.due().await.expect("due").len(),
            1,
            "an uncommitted stamp leaves the message due"
        );
        let rollback = async {
            wait_until_blocked(&pool, 1).await;
            tx.rollback().await.expect("rollback");
        };
        let (second, ()) = tokio::join!(complete(&pool, &repo, &row, false), rollback);
        assert!(second);
    }

    #[test_macros::db_test(migrations = "../migrations")]
    async fn a_delivery_in_progress_beats_every_other_write(pool: PgPool) {
        let (repo, row) = queued(&pool).await;
        let mut tx = pool.begin().await.expect("begin");
        assert!(repo.complete_in(&mut tx, &row, false).await.expect("first"));
        let commit = async {
            wait_until_blocked(&pool, 3).await;
            tx.commit().await.expect("commit");
        };
        let cancel = async {
            let mut conn = pool.acquire().await.expect("connection");
            repo.cancel_in(&mut conn, row.id).await.expect("cancel")
        };
        let reschedule = async {
            let mut conn = pool.acquire().await.expect("connection");
            repo.reschedule_in(&mut conn, row.id, Utc::now())
                .await
                .expect("reschedule")
        };
        let fail = repo.record_failure(&row, "internal_error", true);
        let (canceled, moved, failed, ()) = tokio::join!(cancel, reschedule, fail, commit);
        assert!(!canceled);
        assert!(moved.is_none());
        assert!(!failed.expect("record"));

        let after = stored(&repo, row.id).await;
        assert!(after.sent_at.is_some());
        assert_eq!(after.send_at, row.send_at);
        assert_eq!((after.canceled_at, after.failure), (None, None));
    }

    #[test_macros::db_test(migrations = "../migrations")]
    async fn a_moved_message_ignores_whoever_read_it_before(pool: PgPool) {
        let (repo, row) = queued(&pool).await;
        let mut conn = pool.acquire().await.expect("connection");
        let moved = repo
            .reschedule_in(
                &mut conn,
                row.id,
                row.send_at - chrono::Duration::seconds(1),
            )
            .await
            .expect("reschedule")
            .expect("still open");
        drop(conn);

        assert!(!complete(&pool, &repo, &row, true).await);
        assert!(!repo
            .record_failure(&row, "internal_error", true)
            .await
            .expect("record"));
        assert_eq!(stored(&repo, row.id).await.failure, None);
        assert!(complete(&pool, &repo, &moved, false).await);
    }

    #[test_macros::db_test(migrations = "../migrations")]
    async fn a_canceled_message_is_closed_to_everyone(pool: PgPool) {
        let (repo, row) = queued(&pool).await;
        let mut conn = pool.acquire().await.expect("connection");
        assert!(repo.cancel_in(&mut conn, row.id).await.expect("cancel"));
        assert!(!repo.cancel_in(&mut conn, row.id).await.expect("again"));
        assert!(repo
            .reschedule_in(&mut conn, row.id, Utc::now())
            .await
            .expect("reschedule")
            .is_none());
        drop(conn);

        assert!(!complete(&pool, &repo, &row, true).await);
        assert!(!repo
            .record_failure(&row, "internal_error", true)
            .await
            .expect("record"));
        assert!(repo.due().await.expect("due").is_empty());
    }

    #[test_macros::db_test(migrations = "../migrations")]
    async fn a_failed_message_waits_for_its_author(pool: PgPool) {
        let (repo, row) = queued(&pool).await;
        assert!(repo
            .record_failure(&row, "not_authorized", false)
            .await
            .expect("record"));
        let failed = stored(&repo, row.id).await;
        assert!(failed.sent_at.is_some());
        assert_eq!(failed.failure.as_deref(), Some("not_authorized"));
        assert!(repo.due().await.expect("due").is_empty());

        assert!(!complete(&pool, &repo, &row, false).await);
        assert!(!repo
            .record_failure(&row, "channel_archived", false)
            .await
            .expect("record"));
        assert!(repo
            .record_failure(&row, "channel_archived", true)
            .await
            .expect("record"));
        assert_eq!(
            stored(&repo, row.id).await.failure.as_deref(),
            Some("channel_archived")
        );

        assert!(complete(&pool, &repo, &row, true).await);
        assert_eq!(stored(&repo, row.id).await.failure, None);
        assert!(!complete(&pool, &repo, &row, true).await);
    }

    #[test_macros::db_test(migrations = "../migrations")]
    async fn a_failed_message_is_queued_again_or_canceled(pool: PgPool) {
        let (repo, row) = queued(&pool).await;
        let mut conn = pool.acquire().await.expect("connection");
        assert!(repo
            .record_failure(&row, "not_authorized", false)
            .await
            .expect("record"));
        let again = repo
            .reschedule_in(&mut conn, row.id, row.send_at)
            .await
            .expect("reschedule")
            .expect("open");
        assert_eq!((again.sent_at, again.failure), (None, None));

        assert!(repo
            .record_failure(&row, "not_authorized", false)
            .await
            .expect("record"));
        assert!(repo.cancel_in(&mut conn, row.id).await.expect("cancel"));
    }
}
