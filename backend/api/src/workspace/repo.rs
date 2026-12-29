use chrono::{DateTime, Utc};
use sqlx::types::Json;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use super::models::*;
use crate::auth::models::UserStatus;
use crate::notifications::models::NotifyLevel;

pub struct NewInvite<'a> {
    pub workspace_id: Uuid,
    pub created_by: Uuid,
    pub email: Option<&'a str>,
    pub role: &'a WorkspaceRole,
    pub token: &'a str,
    pub max_uses: i32,
    pub expires_at: DateTime<Utc>,
    pub guest: Option<GuestTerms>,
    pub requested_by: Option<Uuid>,
}

pub struct WorkspaceRepo {
    pool: PgPool,
}

impl WorkspaceRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub async fn begin(&self) -> sqlx::Result<sqlx::Transaction<'_, sqlx::Postgres>> {
        self.pool.begin().await
    }

    pub async fn create_workspace_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        name: &str,
        slug: &str,
        description: Option<&str>,
        owner_id: Uuid,
    ) -> sqlx::Result<Workspace> {
        sqlx::query_as!(
            Workspace,
            r#"
            INSERT INTO workspaces (name, slug, description, owner_id)
            VALUES ($1, $2, $3, $4)
            RETURNING id, name, slug, description, icon_url, owner_id, settings AS "settings!",
                   is_active AS "is_active!", deleted_at, created_at, updated_at
            "#,
            name,
            slug,
            description,
            owner_id
        )
        .fetch_one(&mut **tx)
        .await
    }

    pub async fn invite_requester(&self, invite_id: Uuid) -> sqlx::Result<Option<Uuid>> {
        sqlx::query_scalar!(
            "SELECT requested_by FROM workspace_invites WHERE id = $1",
            invite_id
        )
        .fetch_optional(&self.pool)
        .await
        .map(Option::flatten)
    }

    pub async fn inviter_name(
        &self,
        workspace_id: Uuid,
        user_id: Uuid,
    ) -> sqlx::Result<Option<String>> {
        sqlx::query_scalar!(
            r#"SELECT COALESCE(NULLIF(btrim(wm.display_name), ''), NULLIF(btrim(u.display_name), '')) AS "name"
                 FROM users u
                 LEFT JOIN workspace_members wm ON wm.workspace_id = $1 AND wm.user_id = u.id
                WHERE u.id = $2"#,
            workspace_id,
            user_id
        )
        .fetch_optional(&self.pool)
        .await
        .map(Option::flatten)
    }

    pub async fn find_workspace_by_id(&self, id: Uuid) -> sqlx::Result<Option<Workspace>> {
        sqlx::query_as!(
            Workspace,
            r#"SELECT id, name, slug, description, icon_url, owner_id, settings AS "settings!",
                   is_active AS "is_active!", deleted_at, created_at, updated_at
                 FROM workspaces WHERE id = $1"#,
            id
        )
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn list_user_workspaces(&self, user_id: Uuid) -> sqlx::Result<Vec<Workspace>> {
        sqlx::query_as!(
            Workspace,
            r#"
            SELECT w.id, w.name, w.slug, w.description, w.icon_url, w.owner_id, w.settings AS "settings!",
                   w.is_active AS "is_active!", w.deleted_at, w.created_at, w.updated_at
              FROM workspaces w
              JOIN workspace_members wm ON wm.workspace_id = w.id
             WHERE wm.user_id = $1 AND w.is_active = true
             ORDER BY w.created_at DESC
            "#,
            user_id
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn soft_delete_workspace_in(
        &self,
        conn: &mut PgConnection,
        id: Uuid,
    ) -> sqlx::Result<()> {
        sqlx::query!(
            "UPDATE workspaces SET is_active = false, deleted_at = NOW(), updated_at = NOW() WHERE id = $1",
            id
        )
        .execute(&mut *conn)
        .await?;
        Ok(())
    }

    pub async fn soft_delete_workspace(&self, id: Uuid) -> sqlx::Result<()> {
        let mut tx = self.pool.begin().await?;
        self.soft_delete_workspace_in(&mut tx, id).await?;
        tx.commit().await
    }

    pub async fn hard_delete_workspace_in(
        &self,
        conn: &mut PgConnection,
        id: Uuid,
    ) -> sqlx::Result<()> {
        sqlx::query!("DELETE FROM workspaces WHERE id = $1", id)
            .execute(&mut *conn)
            .await?;
        Ok(())
    }

    pub async fn hard_delete_workspace(&self, id: Uuid) -> sqlx::Result<()> {
        let mut tx = self.pool.begin().await?;
        self.hard_delete_workspace_in(&mut tx, id).await?;
        tx.commit().await
    }

    pub async fn restore_workspace_in(
        &self,
        conn: &mut PgConnection,
        id: Uuid,
    ) -> sqlx::Result<Workspace> {
        sqlx::query_as!(
            Workspace,
            r#"UPDATE workspaces SET is_active = true, deleted_at = NULL, updated_at = NOW() WHERE id = $1
               RETURNING id, name, slug, description, icon_url, owner_id, settings AS "settings!",
                   is_active AS "is_active!", deleted_at, created_at, updated_at"#,
            id
        )
        .fetch_one(&mut *conn)
        .await
    }

    pub async fn restore_workspace(&self, id: Uuid) -> sqlx::Result<Workspace> {
        let mut tx = self.pool.begin().await?;
        let workspace = self.restore_workspace_in(&mut tx, id).await?;
        tx.commit().await?;
        Ok(workspace)
    }

    pub async fn list_deleted_workspaces_for_user(
        &self,
        user_id: Uuid,
        is_instance_admin: bool,
    ) -> sqlx::Result<Vec<Workspace>> {
        if is_instance_admin {
            sqlx::query_as!(
                Workspace,
                r#"SELECT id, name, slug, description, icon_url, owner_id, settings AS "settings!",
                   is_active AS "is_active!", deleted_at, created_at, updated_at
                     FROM workspaces WHERE is_active = false ORDER BY deleted_at DESC"#
            )
            .fetch_all(&self.pool)
            .await
        } else {
            sqlx::query_as!(
                Workspace,
                r#"
                SELECT w.id, w.name, w.slug, w.description, w.icon_url, w.owner_id, w.settings AS "settings!",
                   w.is_active AS "is_active!", w.deleted_at, w.created_at, w.updated_at
                  FROM workspaces w
                  JOIN workspace_members wm ON wm.workspace_id = w.id
                 WHERE wm.user_id = $1 AND w.is_active = false
                   AND wm.role IN ('admin', 'owner')
                 ORDER BY w.deleted_at DESC
                "#,
                user_id
            )
            .fetch_all(&self.pool)
            .await
        }
    }

    pub async fn update_workspace(
        &self,
        id: Uuid,
        name: Option<&str>,
        description: Option<&str>,
        icon_url: Option<&str>,
        settings: &serde_json::Value,
    ) -> sqlx::Result<Workspace> {
        sqlx::query_as!(
            Workspace,
            r#"
            UPDATE workspaces
            SET name = COALESCE($2, name),
                description = COALESCE($3, description),
                settings = COALESCE(settings, '{}'::jsonb) || $5::jsonb,
                -- An empty string clears it. Plain COALESCE could only ever set
                -- an icon, never take one off, so the remove button had nothing
                -- to say.
                icon_url = CASE WHEN $4::text = '' THEN NULL ELSE COALESCE($4, icon_url) END,
                updated_at = NOW()
            WHERE id = $1
            RETURNING id, name, slug, description, icon_url, owner_id, settings AS "settings!",
                   is_active AS "is_active!", deleted_at, created_at, updated_at
            "#,
            id,
            name,
            description,
            icon_url,
            settings
        )
        .fetch_one(&self.pool)
        .await
    }

    pub async fn icons_outside_icons(&self) -> sqlx::Result<Vec<(Uuid, String)>> {
        let rows = sqlx::query!(
            r#"
            SELECT id, icon_url AS "icon_url!" FROM workspaces
             WHERE strpos(icon_url, $1) > 0
               AND strpos(icon_url, $1 || 'icons/') = 0
            "#,
            shared_common::paths::download_prefix()
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|row| (row.id, row.icon_url)).collect())
    }

    pub async fn move_icon(&self, id: Uuid, from: &str, to: &str) -> sqlx::Result<bool> {
        let done = sqlx::query!(
            "UPDATE workspaces SET icon_url = $3 WHERE id = $1 AND icon_url = $2",
            id,
            from,
            to
        )
        .execute(&self.pool)
        .await?;
        Ok(done.rows_affected() == 1)
    }

    pub async fn add_member_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        workspace_id: Uuid,
        user_id: Uuid,
        role: &WorkspaceRole,
    ) -> sqlx::Result<WorkspaceMember> {
        sqlx::query_as!(
            WorkspaceMember,
            r#"
            INSERT INTO workspace_members (workspace_id, user_id, role, guest_kind)
            VALUES ($1, $2, $3, CASE WHEN $3 = 'guest'::workspace_role THEN 'multi'::guest_kind END)
            ON CONFLICT (workspace_id, user_id) DO UPDATE
               SET role = $3, guest_kind = EXCLUDED.guest_kind, guest_until = NULL,
                   guest_invited_by = NULL, guest_warned_at = NULL
            RETURNING workspace_id, user_id, role AS "role: WorkspaceRole", joined_at,
                      (SELECT u.is_bot FROM users u WHERE u.id = $2) AS "is_bot!"
            "#,
            workspace_id,
            user_id,
            role.clone() as WorkspaceRole
        )
        .fetch_one(&mut **tx)
        .await
    }

    pub async fn add_member_if_absent_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        workspace_id: Uuid,
        user_id: Uuid,
        role: &WorkspaceRole,
        guest: Option<GuestTerms>,
    ) -> sqlx::Result<Option<WorkspaceMember>> {
        sqlx::query_as!(
            WorkspaceMember,
            r#"
            INSERT INTO workspace_members
                (workspace_id, user_id, role, guest_kind, guest_until, guest_invited_by)
            SELECT $1, $2, $3,
                   CASE WHEN guest THEN COALESCE($4, 'multi'::guest_kind) END,
                   CASE WHEN guest THEN $5::timestamptz END,
                   CASE WHEN guest THEN $6::uuid END
              FROM (SELECT $3 = 'guest'::workspace_role AS guest) g
            ON CONFLICT (workspace_id, user_id) DO NOTHING
            RETURNING workspace_id, user_id, role AS "role: WorkspaceRole", joined_at,
                      (SELECT u.is_bot FROM users u WHERE u.id = $2) AS "is_bot!"
            "#,
            workspace_id,
            user_id,
            role.clone() as WorkspaceRole,
            guest.map(|g| g.kind) as Option<GuestKind>,
            guest.and_then(|g| g.until),
            guest.and_then(|g| g.invited_by)
        )
        .fetch_optional(&mut **tx)
        .await
    }

    pub async fn add_member(
        &self,
        workspace_id: Uuid,
        user_id: Uuid,
        role: &WorkspaceRole,
        guest_kind: Option<GuestKind>,
    ) -> sqlx::Result<WorkspaceMember> {
        sqlx::query_as!(
            WorkspaceMember,
            r#"
            INSERT INTO workspace_members (workspace_id, user_id, role, guest_kind)
            VALUES ($1, $2, $3,
                    CASE WHEN $3 = 'guest'::workspace_role THEN COALESCE($4, 'multi'::guest_kind) END)
            ON CONFLICT (workspace_id, user_id) DO UPDATE SET role = workspace_members.role
            RETURNING workspace_id, user_id, role AS "role: WorkspaceRole", joined_at,
                      (SELECT u.is_bot FROM users u WHERE u.id = $2) AS "is_bot!"
            "#,
            workspace_id,
            user_id,
            role.clone() as WorkspaceRole,
            guest_kind as Option<GuestKind>
        )
        .fetch_one(&self.pool)
        .await
    }

    pub async fn find_channel_by_name(
        &self,
        workspace_id: Uuid,
        name: &str,
    ) -> sqlx::Result<Option<Channel>> {
        sqlx::query_as!(
            Channel,
            r#"SELECT id, workspace_id, name, channel_type AS "channel_type: ChannelType", topic, description,
                   created_by, is_default AS "is_default!", is_archived AS "is_archived!",
                   settings AS "settings!", created_at, updated_at
                 FROM channels WHERE workspace_id = $1 AND name = $2"#,
            workspace_id,
            name
        )
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn get_member(
        &self,
        workspace_id: Uuid,
        user_id: Uuid,
    ) -> sqlx::Result<Option<WorkspaceMember>> {
        sqlx::query_as!(
            WorkspaceMember,
            r#"SELECT wm.workspace_id, wm.user_id, wm.role AS "role: WorkspaceRole", wm.joined_at, u.is_bot
                 FROM workspace_members wm JOIN users u ON u.id = wm.user_id
                WHERE wm.workspace_id = $1 AND wm.user_id = $2"#,
            workspace_id,
            user_id
        )
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn channel_names(
        &self,
        ids: &[Uuid],
    ) -> sqlx::Result<std::collections::HashMap<Uuid, String>> {
        let rows = sqlx::query!(
            r#"SELECT id, name AS "name!" FROM channels
                WHERE id = ANY($1) AND channel_type NOT IN ('dm', 'group_dm') AND name IS NOT NULL"#,
            ids
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|row| (row.id, row.name)).collect())
    }

    /// Whether these two people are in any channel together. The predicate a
    /// guest's reach is measured by, on both the reading side (the directory)
    /// and the writing side (opening a conversation) -- one rule, asked twice.
    pub async fn share_a_channel(&self, a: Uuid, b: Uuid) -> sqlx::Result<bool> {
        sqlx::query_scalar!(
            r#"
            SELECT EXISTS (
              SELECT 1
                FROM channel_members mine
                JOIN channel_members theirs ON theirs.channel_id = mine.channel_id
               WHERE mine.user_id = $1 AND theirs.user_id = $2
            ) AS "exists!"
            "#,
            a,
            b
        )
        .fetch_one(&self.pool)
        .await
    }

    /// What a guest is allowed to know: the people they share a channel with,
    /// without their addresses. The redaction happens here rather than in the
    /// handler, because a projection a caller has to remember to apply is a
    /// projection the next caller forgets.
    ///
    /// A display name and an avatar are what the UI needs to render a message.
    /// An email is what somebody outside the company needs to phish it.
    pub async fn list_members_visible_to_guest(
        &self,
        workspace_id: Uuid,
        guest_id: Uuid,
        include_deactivated: bool,
    ) -> sqlx::Result<Vec<MemberWithUser>> {
        sqlx::query_as!(
            MemberWithUser,
            r#"
            SELECT wm.workspace_id, wm.user_id, wm.role AS "role: WorkspaceRole", wm.joined_at,
                   '' AS "email!",
                   COALESCE(wm.display_name, u.display_name) AS display_name,
                   COALESCE(wm.avatar_url, u.avatar_url) AS avatar_url,
                   COALESCE(wm.bio, u.bio) AS bio,
                   COALESCE(wm.title, u.title) AS title,
                   COALESCE(wm.pronouns, u.pronouns) AS pronouns,
                   CASE WHEN wm.status_expires_at IS NULL OR wm.status_expires_at > NOW()
                        THEN wm.status_emoji END AS "status_emoji?",
                   CASE WHEN wm.status_expires_at IS NULL OR wm.status_expires_at > NOW()
                        THEN wm.status_text END AS "status_text?",
                   public.notifications_paused_until(wm.workspace_id, u.id, NOW()) AS notifications_paused_until,
                   u.timezone,
                   u.is_bot,
                   u.status = 'suspended' AS "deactivated!",
                   NULL::guest_kind AS "guest_kind?: GuestKind",
                   NULL::timestamptz AS "guest_until?",
                   COALESCE((SELECT jsonb_object_agg(v.field_id, v.value)
                               FROM profile_field_values v
                              WHERE v.workspace_id = wm.workspace_id AND v.user_id = wm.user_id),
                            '{}'::jsonb) AS "profile_fields!: FieldValues"
            FROM workspace_members wm
            JOIN users u ON u.id = wm.user_id
            WHERE wm.workspace_id = $1
              AND ($3 OR u.status <> 'suspended')
              AND (
                wm.user_id = $2
                OR EXISTS (
                  SELECT 1
                    FROM channel_members mine
                    JOIN channel_members theirs ON theirs.channel_id = mine.channel_id
                   WHERE mine.user_id = $2
                     AND theirs.user_id = wm.user_id
                )
              )
            ORDER BY wm.joined_at
            "#,
            workspace_id,
            guest_id,
            include_deactivated
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn list_members_with_users(
        &self,
        workspace_id: Uuid,
        include_deactivated: bool,
    ) -> sqlx::Result<Vec<MemberWithUser>> {
        sqlx::query_as!(
            MemberWithUser,
            r#"
            SELECT wm.workspace_id, wm.user_id, wm.role AS "role: WorkspaceRole", wm.joined_at,
                   CASE WHEN u.is_bot THEN '' ELSE u.email END AS "email!",
                   COALESCE(wm.display_name, u.display_name) AS display_name,
                   COALESCE(wm.avatar_url, u.avatar_url) AS avatar_url,
                   COALESCE(wm.bio, u.bio) AS bio,
                   COALESCE(wm.title, u.title) AS title,
                   COALESCE(wm.pronouns, u.pronouns) AS pronouns,
                   CASE WHEN wm.status_expires_at IS NULL OR wm.status_expires_at > NOW()
                        THEN wm.status_emoji END AS "status_emoji?",
                   CASE WHEN wm.status_expires_at IS NULL OR wm.status_expires_at > NOW()
                        THEN wm.status_text END AS "status_text?",
                   public.notifications_paused_until(wm.workspace_id, u.id, NOW()) AS notifications_paused_until,
                   u.timezone,
                   u.is_bot,
                   u.status = 'suspended' AS "deactivated!",
                   wm.guest_kind AS "guest_kind: GuestKind",
                   wm.guest_until,
                   COALESCE((SELECT jsonb_object_agg(v.field_id, v.value)
                               FROM profile_field_values v
                              WHERE v.workspace_id = wm.workspace_id AND v.user_id = wm.user_id),
                            '{}'::jsonb) AS "profile_fields!: FieldValues"
            FROM workspace_members wm
            JOIN users u ON u.id = wm.user_id
            WHERE wm.workspace_id = $1
              AND ($2 OR u.status <> 'suspended')
            ORDER BY wm.joined_at
            "#,
            workspace_id,
            include_deactivated
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn list_former_members(
        &self,
        workspace_id: Uuid,
        guest_id: Option<Uuid>,
    ) -> sqlx::Result<Vec<FormerMember>> {
        sqlx::query_as!(
            FormerMember,
            r#"
            SELECT d.user_id,
                   COALESCE(d.display_name, u.display_name) AS display_name,
                   COALESCE(d.avatar_url, u.avatar_url) AS avatar_url
              FROM workspace_departures d
              JOIN users u ON u.id = d.user_id
             WHERE d.workspace_id = $1
               AND NOT EXISTS (
                     SELECT 1 FROM workspace_members wm
                      WHERE wm.workspace_id = d.workspace_id AND wm.user_id = d.user_id
                   )
               AND (
                     $2::uuid IS NULL
                     OR EXISTS (
                       SELECT 1
                         FROM messages m
                         JOIN channel_members mine
                           ON mine.channel_id = m.channel_id AND mine.user_id = $2
                        WHERE m.user_id = d.user_id
                     )
                   )
             ORDER BY d.left_at, d.user_id
            "#,
            workspace_id,
            guest_id
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn update_member_role(
        &self,
        conn: &mut PgConnection,
        workspace_id: Uuid,
        user_id: Uuid,
        role: &WorkspaceRole,
    ) -> sqlx::Result<WorkspaceMember> {
        sqlx::query_as!(
            WorkspaceMember,
            r#"UPDATE workspace_members
                  SET role = $3,
                      guest_kind = CASE WHEN $3 = 'guest'::workspace_role
                                        THEN COALESCE(guest_kind, 'multi'::guest_kind) END,
                      guest_until = CASE WHEN $3 = 'guest'::workspace_role THEN guest_until END,
                      guest_invited_by = CASE WHEN $3 = 'guest'::workspace_role THEN guest_invited_by END,
                      guest_warned_at = CASE WHEN $3 = 'guest'::workspace_role THEN guest_warned_at END
                WHERE workspace_id = $1 AND user_id = $2
               RETURNING workspace_id, user_id, role AS "role: WorkspaceRole", joined_at,
                         (SELECT u.is_bot FROM users u WHERE u.id = $2) AS "is_bot!""#,
            workspace_id,
            user_id,
            role.clone() as WorkspaceRole
        )
        .fetch_one(&mut *conn)
        .await
    }

    pub async fn lock_owners(
        &self,
        conn: &mut PgConnection,
        workspace_id: Uuid,
        except: Uuid,
    ) -> sqlx::Result<i64> {
        sqlx::query!(
            "SELECT id FROM workspaces WHERE id = $1 FOR UPDATE",
            workspace_id
        )
        .fetch_optional(&mut *conn)
        .await?;
        sqlx::query_scalar!(
            r#"SELECT COUNT(*) AS "count!"
                 FROM workspace_members wm JOIN users u ON u.id = wm.user_id
                WHERE wm.workspace_id = $1 AND wm.role = 'owner' AND wm.user_id <> $2
                  AND u.status = 'active' AND NOT u.is_bot"#,
            workspace_id,
            except
        )
        .fetch_one(&mut *conn)
        .await
    }

    pub async fn hand_over_owner_id(
        &self,
        conn: &mut PgConnection,
        workspace_id: Uuid,
        from: Uuid,
    ) -> sqlx::Result<()> {
        sqlx::query!(
            r"
            UPDATE workspaces w SET owner_id = next.user_id
              FROM (SELECT wm.user_id
                      FROM workspace_members wm JOIN users u ON u.id = wm.user_id
                     WHERE wm.workspace_id = $1 AND wm.role = 'owner' AND wm.user_id <> $2
                       AND u.status = 'active' AND NOT u.is_bot
                     ORDER BY wm.joined_at, wm.user_id
                     LIMIT 1) next
             WHERE w.id = $1 AND w.owner_id = $2
            ",
            workspace_id,
            from
        )
        .execute(&mut *conn)
        .await?;
        Ok(())
    }

    pub async fn claim_owner_id(
        &self,
        conn: &mut PgConnection,
        workspace_id: Uuid,
        user_id: Uuid,
    ) -> sqlx::Result<()> {
        sqlx::query!(
            r"
            UPDATE workspaces w SET owner_id = $2
             WHERE w.id = $1
               AND NOT EXISTS (
                   SELECT 1 FROM workspace_members wm JOIN users u ON u.id = wm.user_id
                    WHERE wm.workspace_id = w.id AND wm.user_id = w.owner_id
                      AND wm.role = 'owner' AND u.status = 'active'
               )
            ",
            workspace_id,
            user_id
        )
        .execute(&mut *conn)
        .await?;
        Ok(())
    }

    pub async fn count(&self) -> sqlx::Result<i64> {
        sqlx::query_scalar!(r#"SELECT COUNT(*) AS "count!" FROM workspaces"#)
            .fetch_one(&self.pool)
            .await
    }

    pub async fn list_for_instance(
        &self,
        limit: i64,
        offset: i64,
    ) -> sqlx::Result<Vec<AdminWorkspace>> {
        sqlx::query_as!(
            AdminWorkspace,
            r#"
            SELECT w.id, w.name, w.slug, w.owner_id, w.is_active AS "is_active!", w.created_at,
                   COALESCE((
                       SELECT jsonb_agg(jsonb_build_object(
                                  'user_id', u.id,
                                  'display_name', COALESCE(wm.display_name, u.display_name),
                                  'email', u.email,
                                  'role', wm.role,
                                  'status', u.status
                              ) ORDER BY wm.joined_at, u.id)
                         FROM workspace_members wm JOIN users u ON u.id = wm.user_id
                        WHERE wm.workspace_id = w.id AND wm.role = 'owner' AND NOT u.is_bot
                   ), '[]'::jsonb) AS "owners!: Json<Vec<WorkspacePerson>>"
              FROM workspaces w
             ORDER BY w.created_at DESC
             LIMIT $1 OFFSET $2
            "#,
            limit,
            offset
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn people_for_instance(
        &self,
        workspace_id: Uuid,
    ) -> sqlx::Result<Vec<WorkspacePerson>> {
        sqlx::query_as!(
            WorkspacePerson,
            r#"
            SELECT u.id AS user_id, COALESCE(wm.display_name, u.display_name) AS display_name,
                   u.email, wm.role AS "role: WorkspaceRole", u.status AS "status: UserStatus"
              FROM workspace_members wm JOIN users u ON u.id = wm.user_id
             WHERE wm.workspace_id = $1 AND NOT u.is_bot
             ORDER BY wm.joined_at, u.id
            "#,
            workspace_id
        )
        .fetch_all(&self.pool)
        .await
    }

    /// Removal also drops the channel memberships. Leaving them behind meant the
    /// realtime gateway — which only checks `channel_members` — kept delivering,
    /// and re-adding the person silently restored every private channel they had
    /// ever been in.
    pub async fn remove_member_in(
        &self,
        conn: &mut PgConnection,
        workspace_id: Uuid,
        user_id: Uuid,
    ) -> sqlx::Result<Vec<Uuid>> {
        sqlx::query!(
            r"
            INSERT INTO conversation_departures
                (channel_id, user_id, role, joined_at, last_read_at, last_read_message_id,
                 is_starred, muted, mention_count, notify_level)
            SELECT cm.channel_id, cm.user_id, cm.role, cm.joined_at, cm.last_read_at,
                   cm.last_read_message_id, COALESCE(cm.is_starred, false), cm.muted,
                   cm.mention_count, cm.notify_level
              FROM channel_members cm
              JOIN channels c ON c.id = cm.channel_id
             WHERE c.workspace_id = $1
               AND cm.user_id = $2
               AND c.channel_type IN ('dm', 'group_dm')
            ON CONFLICT (channel_id, user_id) DO UPDATE SET left_at = NOW()
            ",
            workspace_id,
            user_id
        )
        .execute(&mut *conn)
        .await?;

        let channel_ids: Vec<Uuid> = sqlx::query_scalar!(
            r"
            DELETE FROM channel_members cm
             USING channels c
             WHERE cm.channel_id = c.id
               AND c.workspace_id = $1
               AND cm.user_id = $2
            RETURNING cm.channel_id
            ",
            workspace_id,
            user_id
        )
        .fetch_all(&mut *conn)
        .await?;

        sqlx::query!(
            r"
            WITH gone AS (
                DELETE FROM workspace_members WHERE workspace_id = $1 AND user_id = $2
                RETURNING workspace_id, user_id, display_name, avatar_url
            )
            INSERT INTO workspace_departures (workspace_id, user_id, display_name, avatar_url)
            SELECT workspace_id, user_id, display_name, avatar_url FROM gone
            ON CONFLICT (workspace_id, user_id) DO UPDATE
               SET display_name = EXCLUDED.display_name,
                   avatar_url = EXCLUDED.avatar_url,
                   left_at = NOW()
            ",
            workspace_id,
            user_id
        )
        .execute(&mut *conn)
        .await?;

        Ok(channel_ids)
    }

    pub async fn restore_profile_in(
        conn: &mut PgConnection,
        workspace_id: Uuid,
        user_id: Uuid,
    ) -> sqlx::Result<()> {
        sqlx::query!(
            r"
            WITH back AS (
                DELETE FROM workspace_departures WHERE workspace_id = $1 AND user_id = $2
                RETURNING display_name, avatar_url
            )
            UPDATE workspace_members wm
               SET display_name = COALESCE(wm.display_name, back.display_name),
                   avatar_url = COALESCE(wm.avatar_url, back.avatar_url)
              FROM back
             WHERE wm.workspace_id = $1 AND wm.user_id = $2
            ",
            workspace_id,
            user_id
        )
        .execute(&mut *conn)
        .await?;
        Ok(())
    }

    pub async fn restore_conversations_in(
        conn: &mut PgConnection,
        workspace_id: Uuid,
        user_id: Uuid,
    ) -> sqlx::Result<Vec<Uuid>> {
        sqlx::query_scalar!(
            r#"
            WITH back AS (
                DELETE FROM conversation_departures d
                 USING channels c
                 WHERE c.id = d.channel_id
                   AND c.workspace_id = $1
                   AND d.user_id = $2
                RETURNING d.channel_id, d.user_id, d.role, d.joined_at, d.last_read_at,
                          d.last_read_message_id, d.is_starred, d.muted, d.mention_count,
                          d.notify_level
            )
            INSERT INTO channel_members
                (channel_id, user_id, role, joined_at, last_read_at, last_read_msg,
                 last_read_message_id, is_starred, muted, mention_count, notify_level,
                 unread_count)
            SELECT b.channel_id, b.user_id, b.role, b.joined_at, b.last_read_at,
                   b.last_read_message_id, b.last_read_message_id, b.is_starred, b.muted,
                   b.mention_count, b.notify_level,
                   (SELECT COUNT(*)::int FROM messages m
                     WHERE m.channel_id = b.channel_id
                       AND m.deleted_at IS NULL
                       AND (m.thread_parent_id IS NULL OR m.metadata->>'also_in_channel' = 'true')
                       AND m.user_id <> b.user_id
                       AND (b.last_read_at IS NULL OR m.created_at > b.last_read_at))
              FROM back b
            ON CONFLICT (channel_id, user_id) DO NOTHING
            RETURNING channel_id
            "#,
            workspace_id,
            user_id
        )
        .fetch_all(&mut *conn)
        .await
    }

    pub async fn remove_member(
        &self,
        workspace_id: Uuid,
        user_id: Uuid,
    ) -> sqlx::Result<Vec<Uuid>> {
        let mut tx = self.pool.begin().await?;
        let channel_ids = self
            .remove_member_in(&mut tx, workspace_id, user_id)
            .await?;
        tx.commit().await?;
        Ok(channel_ids)
    }

    pub async fn create_invite_in(
        conn: &mut PgConnection,
        invite: NewInvite<'_>,
    ) -> sqlx::Result<WorkspaceInvite> {
        sqlx::query_as!(
            WorkspaceInvite,
            r#"
            INSERT INTO workspace_invites
                (workspace_id, created_by, email, role, token, max_uses, expires_at,
                 guest_kind, guest_until, requested_by)
            VALUES ($1, $2, lower($3), $4, $5, $6, $7, $8, $9, $10)
            RETURNING id, workspace_id, created_by, email, role AS "role: WorkspaceRole", token, max_uses,
                   use_count AS "use_count!", expires_at, created_at,
                   guest_kind AS "guest_kind: GuestKind", guest_until,
                   ARRAY(SELECT c.channel_id FROM workspace_invite_channels c
                          WHERE c.invite_id = workspace_invites.id) AS "channel_ids!"
            "#,
            invite.workspace_id,
            invite.created_by,
            invite.email,
            invite.role.clone() as WorkspaceRole,
            invite.token,
            invite.max_uses,
            invite.expires_at,
            invite.guest.map(|g| g.kind) as Option<GuestKind>,
            invite.guest.and_then(|g| g.until),
            invite.requested_by
        )
        .fetch_one(&mut *conn)
        .await
    }

    pub async fn add_invite_channels_in(
        conn: &mut PgConnection,
        invite_id: Uuid,
        channel_ids: &[Uuid],
    ) -> sqlx::Result<()> {
        sqlx::query!(
            "INSERT INTO workspace_invite_channels (invite_id, channel_id)
             SELECT $1, unnest($2::uuid[]) ON CONFLICT DO NOTHING",
            invite_id,
            channel_ids
        )
        .execute(conn)
        .await?;
        Ok(())
    }

    pub async fn find_invite_by_token(&self, token: &str) -> sqlx::Result<Option<WorkspaceInvite>> {
        sqlx::query_as!(
            WorkspaceInvite,
            r#"SELECT id, workspace_id, created_by, email, role AS "role: WorkspaceRole", token, max_uses,
                   use_count AS "use_count!", expires_at, created_at,
                   guest_kind AS "guest_kind: GuestKind", guest_until,
                   ARRAY(SELECT c.channel_id FROM workspace_invite_channels c
                          WHERE c.invite_id = workspace_invites.id) AS "channel_ids!"
                 FROM workspace_invites WHERE token = $1"#,
            token
        )
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn find_invite_by_id(&self, id: Uuid) -> sqlx::Result<Option<WorkspaceInvite>> {
        sqlx::query_as!(
            WorkspaceInvite,
            r#"SELECT id, workspace_id, created_by, email, role AS "role: WorkspaceRole", token, max_uses,
                   use_count AS "use_count!", expires_at, created_at,
                   guest_kind AS "guest_kind: GuestKind", guest_until,
                   ARRAY(SELECT c.channel_id FROM workspace_invite_channels c
                          WHERE c.invite_id = workspace_invites.id) AS "channel_ids!"
                 FROM workspace_invites WHERE id = $1"#,
            id
        )
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn claim_invite_use_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        id: Uuid,
    ) -> sqlx::Result<Option<WorkspaceInvite>> {
        sqlx::query_as!(
            WorkspaceInvite,
            r#"
            UPDATE workspace_invites
            SET use_count = use_count + 1
            WHERE id = $1
              AND (max_uses IS NULL OR use_count < max_uses)
            RETURNING id, workspace_id, created_by, email, role AS "role: WorkspaceRole", token, max_uses,
                   use_count AS "use_count!", expires_at, created_at,
                   guest_kind AS "guest_kind: GuestKind", guest_until,
                   ARRAY(SELECT c.channel_id FROM workspace_invite_channels c
                          WHERE c.invite_id = workspace_invites.id) AS "channel_ids!"
            "#,
            id
        )
        .fetch_optional(&mut **tx)
        .await
    }

    pub async fn list_invites(&self, workspace_id: Uuid) -> sqlx::Result<Vec<WorkspaceInvite>> {
        sqlx::query_as!(
            WorkspaceInvite,
            r#"SELECT id, workspace_id, created_by, email, role AS "role: WorkspaceRole", token, max_uses,
                   use_count AS "use_count!", expires_at, created_at,
                   guest_kind AS "guest_kind: GuestKind", guest_until,
                   ARRAY(SELECT c.channel_id FROM workspace_invite_channels c
                          WHERE c.invite_id = workspace_invites.id) AS "channel_ids!"
                 FROM workspace_invites WHERE workspace_id = $1 ORDER BY created_at DESC"#,
            workspace_id
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn find_live_email_invite(
        &self,
        email: &str,
    ) -> sqlx::Result<Option<WorkspaceInvite>> {
        sqlx::query_as!(
            WorkspaceInvite,
            r#"SELECT id, workspace_id, created_by, email, role AS "role: WorkspaceRole", token, max_uses,
                   use_count AS "use_count!", expires_at, created_at,
                   guest_kind AS "guest_kind: GuestKind", guest_until,
                   ARRAY(SELECT c.channel_id FROM workspace_invite_channels c
                          WHERE c.invite_id = workspace_invites.id) AS "channel_ids!"
                 FROM workspace_invites
                WHERE email = lower($1)
                  AND expires_at >= NOW()
                  AND (max_uses IS NULL OR use_count < max_uses)
                ORDER BY created_at DESC
                LIMIT 1"#,
            email
        )
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn workspace_that_invited(&self, email: &str) -> sqlx::Result<Option<String>> {
        sqlx::query_scalar!(
            r#"SELECT COALESCE(
                   (SELECT w.name FROM workspace_invites i
                      JOIN workspaces w ON w.id = i.workspace_id
                     WHERE i.email = lower($1) AND w.deleted_at IS NULL
                     ORDER BY i.created_at DESC LIMIT 1),
                   (SELECT w.name FROM workspace_members m
                      JOIN users u ON u.id = m.user_id
                      JOIN workspaces w ON w.id = m.workspace_id
                     WHERE u.email = lower($1) AND w.deleted_at IS NULL
                     ORDER BY m.joined_at LIMIT 1)
               ) AS name"#,
            email
        )
        .fetch_one(&self.pool)
        .await
    }

    pub async fn delete_link_invites_by(
        &self,
        workspace_id: Option<Uuid>,
        created_by: Uuid,
    ) -> sqlx::Result<Vec<RevokedInvite>> {
        sqlx::query_as!(
            RevokedInvite,
            r"DELETE FROM workspace_invites
               WHERE created_by = $2
                 AND email IS NULL
                 AND ($1::uuid IS NULL OR workspace_id = $1)
              RETURNING id, workspace_id",
            workspace_id,
            created_by
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn delete_invite(&self, id: Uuid) -> sqlx::Result<()> {
        sqlx::query!("DELETE FROM workspace_invites WHERE id = $1", id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn create_channel(
        &self,
        workspace_id: Uuid,
        name: &str,
        channel_type: &ChannelType,
        description: Option<&str>,
        created_by: Uuid,
        is_default: bool,
    ) -> sqlx::Result<Channel> {
        sqlx::query_as!(
            Channel,
            r#"
            INSERT INTO channels (workspace_id, name, channel_type, description, created_by, is_default)
            VALUES ($1, $2, $3, $4, $5, $6)
            RETURNING id, workspace_id, name, channel_type AS "channel_type: ChannelType", topic, description,
                   created_by, is_default AS "is_default!", is_archived AS "is_archived!",
                   settings AS "settings!", created_at, updated_at
            "#,
            workspace_id,
            name,
            channel_type.clone() as ChannelType,
            description,
            created_by,
            is_default
        )
        .fetch_one(&self.pool)
        .await
    }

    pub async fn create_channel_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        workspace_id: Uuid,
        name: &str,
        channel_type: &ChannelType,
        description: Option<&str>,
        created_by: Uuid,
        is_default: bool,
    ) -> sqlx::Result<Channel> {
        sqlx::query_as!(
            Channel,
            r#"
            INSERT INTO channels (workspace_id, name, channel_type, description, created_by, is_default)
            VALUES ($1, $2, $3, $4, $5, $6)
            RETURNING id, workspace_id, name, channel_type AS "channel_type: ChannelType", topic, description,
                   created_by, is_default AS "is_default!", is_archived AS "is_archived!",
                   settings AS "settings!", created_at, updated_at
            "#,
            workspace_id,
            name,
            channel_type.clone() as ChannelType,
            description,
            created_by,
            is_default
        )
        .fetch_one(&mut **tx)
        .await
    }

    pub async fn find_channel_by_id(&self, id: Uuid) -> sqlx::Result<Option<Channel>> {
        sqlx::query_as!(
            Channel,
            r#"SELECT id, workspace_id, name, channel_type AS "channel_type: ChannelType", topic, description,
                   created_by, is_default AS "is_default!", is_archived AS "is_archived!",
                   settings AS "settings!", created_at, updated_at
                 FROM channels WHERE id = $1"#,
            id
        )
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn list_default_channels_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        workspace_id: Uuid,
    ) -> sqlx::Result<Vec<Channel>> {
        sqlx::query_as!(
            Channel,
            r#"SELECT id, workspace_id, name, channel_type AS "channel_type: ChannelType", topic, description,
                   created_by, is_default AS "is_default!", is_archived AS "is_archived!",
                   settings AS "settings!", created_at, updated_at
                 FROM channels WHERE workspace_id = $1 AND is_archived = false AND is_default = true ORDER BY name"#,
            workspace_id
        )
        .fetch_all(&mut **tx)
        .await
    }

    pub async fn open_channels_among_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        workspace_id: Uuid,
        channel_ids: &[Uuid],
    ) -> sqlx::Result<Vec<Uuid>> {
        sqlx::query_scalar!(
            "SELECT id FROM channels
              WHERE workspace_id = $1 AND id = ANY($2) AND NOT is_archived
                AND channel_type IN ('public', 'private')
              ORDER BY name",
            workspace_id,
            channel_ids
        )
        .fetch_all(&mut **tx)
        .await
    }

    pub async fn update_channel(
        &self,
        conn: &mut PgConnection,
        id: Uuid,
        name: Option<&str>,
        topic: Option<&str>,
        description: Option<&str>,
    ) -> sqlx::Result<Channel> {
        sqlx::query_as!(
            Channel,
            r#"
            UPDATE channels
            SET name = COALESCE($2, name),
                topic = COALESCE($3, topic),
                description = COALESCE($4, description),
                updated_at = NOW()
            WHERE id = $1
            RETURNING id, workspace_id, name, channel_type AS "channel_type: ChannelType", topic, description,
                   created_by, is_default AS "is_default!", is_archived AS "is_archived!",
                   settings AS "settings!", created_at, updated_at
            "#,
            id,
            name,
            topic,
            description
        )
        .fetch_one(&mut *conn)
        .await
    }

    /// Merged into `settings` rather than replacing it: the column is a bag
    /// that later features will also want, and a whole-object write would
    /// silently drop whatever they put there.
    pub async fn merge_channel_settings(
        &self,
        conn: &mut PgConnection,
        id: Uuid,
        patch: &serde_json::Value,
    ) -> sqlx::Result<Channel> {
        sqlx::query_as!(
            Channel,
            r#"
            UPDATE channels
               SET settings = COALESCE(settings, '{}'::jsonb) || $2::jsonb,
                   updated_at = NOW()
             WHERE id = $1
            RETURNING id, workspace_id, name, channel_type AS "channel_type: ChannelType", topic, description,
                   created_by, is_default AS "is_default!", is_archived AS "is_archived!",
                   settings AS "settings!", created_at, updated_at
            "#,
            id,
            patch
        )
        .fetch_one(&mut *conn)
        .await
    }

    pub async fn set_channel_type(
        &self,
        conn: &mut PgConnection,
        id: Uuid,
        from: ChannelType,
        to: ChannelType,
    ) -> sqlx::Result<Option<Channel>> {
        sqlx::query_as!(
            Channel,
            r#"
            UPDATE channels
               SET channel_type = $3, updated_at = NOW()
             WHERE id = $1 AND channel_type = $2
            RETURNING id, workspace_id, name, channel_type AS "channel_type: ChannelType", topic, description,
                   created_by, is_default AS "is_default!", is_archived AS "is_archived!",
                   settings AS "settings!", created_at, updated_at
            "#,
            id,
            from as ChannelType,
            to as ChannelType
        )
        .fetch_optional(&mut *conn)
        .await
    }

    pub async fn channel_contents(&self, id: Uuid) -> sqlx::Result<(i64, i64)> {
        let counts = sqlx::query!(
            r#"
            SELECT (SELECT COUNT(*) FROM messages
                     WHERE channel_id = $1 AND deleted_at IS NULL) AS "messages!",
                   (SELECT COUNT(*) FROM files f
                      JOIN messages m ON m.id = f.message_id
                     WHERE m.channel_id = $1 AND m.deleted_at IS NULL) AS "files!"
            "#,
            id
        )
        .fetch_one(&self.pool)
        .await?;
        Ok((counts.messages, counts.files))
    }

    pub async fn set_archived(
        &self,
        conn: &mut PgConnection,
        id: Uuid,
        archived: bool,
    ) -> sqlx::Result<bool> {
        let result = sqlx::query!(
            "UPDATE channels SET is_archived = $2, updated_at = NOW() WHERE id = $1 AND is_archived <> $2",
            id,
            archived
        )
        .execute(conn)
        .await?;
        Ok(result.rows_affected() > 0)
    }

    pub async fn add_channel_member(
        &self,
        channel_id: Uuid,
        user_id: Uuid,
        role: &ChannelRole,
    ) -> sqlx::Result<ChannelMember> {
        sqlx::query_as!(
            ChannelMember,
            r#"
            INSERT INTO channel_members (channel_id, user_id, role)
            VALUES ($1, $2, $3)
            ON CONFLICT (channel_id, user_id) DO UPDATE SET channel_id = EXCLUDED.channel_id
            RETURNING channel_id, user_id, role AS "role: ChannelRole", last_read_at, last_read_msg,
                   is_starred AS "is_starred!", joined_at
            "#,
            channel_id,
            user_id,
            role.clone() as ChannelRole
        )
        .fetch_one(&self.pool)
        .await
    }

    pub async fn add_channel_member_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        channel_id: Uuid,
        user_id: Uuid,
        role: &ChannelRole,
    ) -> sqlx::Result<Option<ChannelMember>> {
        sqlx::query_as!(
            ChannelMember,
            r#"
            INSERT INTO channel_members (channel_id, user_id, role)
            VALUES ($1, $2, $3)
            ON CONFLICT (channel_id, user_id) DO NOTHING
            RETURNING channel_id, user_id, role AS "role: ChannelRole", last_read_at, last_read_msg,
                   is_starred AS "is_starred!", joined_at
            "#,
            channel_id,
            user_id,
            role.clone() as ChannelRole
        )
        .fetch_optional(&mut **tx)
        .await
    }

    pub async fn update_channel_member_role(
        &self,
        channel_id: Uuid,
        user_id: Uuid,
        role: &ChannelRole,
    ) -> sqlx::Result<ChannelMember> {
        sqlx::query_as!(
            ChannelMember,
            r#"UPDATE channel_members SET role = $3 WHERE channel_id = $1 AND user_id = $2
               RETURNING channel_id, user_id, role AS "role: ChannelRole", last_read_at, last_read_msg,
                   is_starred AS "is_starred!", joined_at"#,
            channel_id,
            user_id,
            role.clone() as ChannelRole
        )
        .fetch_one(&self.pool)
        .await
    }

    pub async fn list_channel_bookmarks(
        &self,
        channel_id: Uuid,
    ) -> sqlx::Result<Vec<ChannelBookmark>> {
        sqlx::query_as!(
            ChannelBookmark,
            "SELECT id, channel_id, created_by, label, url, emoji, position, created_at FROM channel_bookmarks WHERE channel_id = $1 ORDER BY position, created_at",
            channel_id
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn create_channel_bookmark(
        &self,
        channel_id: Uuid,
        created_by: Uuid,
        label: &str,
        url: &str,
        emoji: Option<&str>,
    ) -> sqlx::Result<ChannelBookmark> {
        sqlx::query_as!(
            ChannelBookmark,
            r"
            INSERT INTO channel_bookmarks (channel_id, created_by, label, url, emoji, position)
            VALUES ($1, $2, $3, $4, $5,
                    COALESCE((SELECT MAX(position) + 1 FROM channel_bookmarks WHERE channel_id = $1), 0))
            RETURNING id, channel_id, created_by, label, url, emoji, position, created_at
            ",
            channel_id,
            created_by,
            label,
            url,
            emoji
        )
        .fetch_one(&self.pool)
        .await
    }

    pub async fn find_channel_bookmark(&self, id: Uuid) -> sqlx::Result<Option<ChannelBookmark>> {
        sqlx::query_as!(
            ChannelBookmark,
            "SELECT id, channel_id, created_by, label, url, emoji, position, created_at FROM channel_bookmarks WHERE id = $1",
            id
        )
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn delete_channel_bookmark(&self, id: Uuid) -> sqlx::Result<()> {
        sqlx::query!("DELETE FROM channel_bookmarks WHERE id = $1", id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn get_channel_member(
        &self,
        channel_id: Uuid,
        user_id: Uuid,
    ) -> sqlx::Result<Option<ChannelMember>> {
        sqlx::query_as!(
            ChannelMember,
            r#"SELECT channel_id, user_id, role AS "role: ChannelRole", last_read_at, last_read_msg,
                   is_starred AS "is_starred!", joined_at
                 FROM channel_members WHERE channel_id = $1 AND user_id = $2"#,
            channel_id,
            user_id
        )
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn list_channel_members(&self, channel_id: Uuid) -> sqlx::Result<Vec<ChannelMember>> {
        sqlx::query_as!(
            ChannelMember,
            r#"SELECT channel_id, user_id, role AS "role: ChannelRole", last_read_at, last_read_msg,
                   is_starred AS "is_starred!", joined_at
                 FROM channel_members WHERE channel_id = $1 ORDER BY joined_at"#,
            channel_id
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn remove_channel_member_in(
        &self,
        conn: &mut PgConnection,
        channel_id: Uuid,
        user_id: Uuid,
    ) -> sqlx::Result<()> {
        sqlx::query!(
            "DELETE FROM channel_members WHERE channel_id = $1 AND user_id = $2",
            channel_id,
            user_id
        )
        .execute(&mut *conn)
        .await?;
        Ok(())
    }

    pub async fn remove_channel_member(&self, channel_id: Uuid, user_id: Uuid) -> sqlx::Result<()> {
        let mut tx = self.pool.begin().await?;
        self.remove_channel_member_in(&mut tx, channel_id, user_id)
            .await?;
        tx.commit().await
    }

    pub async fn list_user_channels(
        &self,
        workspace_id: Uuid,
        user_id: Uuid,
    ) -> sqlx::Result<Vec<Channel>> {
        sqlx::query_as!(
            Channel,
            r#"
            SELECT c.id, c.workspace_id, c.name, c.channel_type AS "channel_type: ChannelType", c.topic, c.description,
                   c.created_by, c.is_default AS "is_default!", c.is_archived AS "is_archived!",
                   c.settings AS "settings!", c.created_at, c.updated_at
              FROM channels c
              JOIN channel_members cm ON cm.channel_id = c.id
             WHERE c.workspace_id = $1 AND cm.user_id = $2 AND c.is_archived = false
               AND c.channel_type IN ('public', 'private')
             ORDER BY c.is_default DESC, c.name
            "#,
            workspace_id,
            user_id
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn list_browsable_channels(
        &self,
        workspace_id: Uuid,
        user_id: Uuid,
    ) -> sqlx::Result<Vec<BrowsableChannel>> {
        sqlx::query_as!(
            BrowsableChannel,
            r#"
            SELECT c.id,
                   c.workspace_id,
                   c.name,
                   c.channel_type AS "channel_type: ChannelType",
                   c.topic,
                   c.description,
                   c.is_default AS "is_default!",
                   c.is_archived AS "is_archived!",
                   c.created_at,
                   COUNT(cm.user_id) AS "member_count!",
                   COALESCE(BOOL_OR(cm.user_id = $2), false) AS "is_member!"
            FROM channels c
            LEFT JOIN channel_members cm ON cm.channel_id = c.id
            WHERE c.workspace_id = $1
              AND (
                    c.channel_type = 'public'
                 OR (c.channel_type = 'private'
                     AND c.is_archived
                     AND EXISTS (SELECT 1 FROM channel_members m
                                  WHERE m.channel_id = c.id AND m.user_id = $2))
              )
            GROUP BY c.id
            ORDER BY c.is_archived, c.channel_type = 'private', c.name
            "#,
            workspace_id,
            user_id
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn set_channel_muted(
        &self,
        channel_id: Uuid,
        user_id: Uuid,
        muted: bool,
    ) -> sqlx::Result<bool> {
        let result = sqlx::query!(
            "UPDATE channel_members SET muted = $3 WHERE channel_id = $1 AND user_id = $2",
            channel_id,
            user_id,
            muted
        )
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected() > 0)
    }

    pub async fn channel_preferences(
        &self,
        workspace_id: Uuid,
        user_id: Uuid,
    ) -> sqlx::Result<Vec<ChannelPreference>> {
        sqlx::query_as!(
            ChannelPreference,
            r#"
            SELECT c.id AS channel_id, cm.muted AS "muted!",
                   cm.notify_level AS "notify_level: NotifyLevel",
                   effective_notify_level(cm.notify_level, wm.notify_default, c.channel_type)
                       AS "effective_notify_level!: NotifyLevel"
              FROM channels c
              JOIN channel_members cm ON cm.channel_id = c.id
              JOIN workspace_members wm ON wm.workspace_id = c.workspace_id AND wm.user_id = cm.user_id
             WHERE c.workspace_id = $1 AND cm.user_id = $2
            "#,
            workspace_id,
            user_id
        )
        .fetch_all(&self.pool)
        .await
    }

    /// Reads the denormalised counter rather than asking, once per channel,
    /// whether any message is newer than the read mark. The old shape grew with
    /// message volume; this one is bounded by how many channels the user is in.
    pub async fn unread_channel_ids(
        &self,
        workspace_id: Uuid,
        user_id: Uuid,
    ) -> sqlx::Result<Vec<Uuid>> {
        sqlx::query_scalar!(
            r"
            SELECT c.id
            FROM channels c
            JOIN channel_members cm ON cm.channel_id = c.id
            WHERE c.workspace_id = $1 AND cm.user_id = $2 AND c.is_archived = false
              AND cm.unread_count > 0
            ",
            workspace_id,
            user_id
        )
        .fetch_all(&self.pool)
        .await
    }
}
