use sqlx::PgPool;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HuddleSeat {
    pub workspace_id: Uuid,
    pub channel_id: Option<Uuid>,
    pub dm_partner_id: Option<Uuid>,
    pub initiated_by: Uuid,
    pub ended: bool,
}

pub async fn huddle_seat(
    db: &PgPool,
    huddle_id: Uuid,
    user_id: Uuid,
) -> sqlx::Result<Option<HuddleSeat>> {
    sqlx::query_as!(
        HuddleSeat,
        r#"SELECT h.workspace_id, h.channel_id, h.dm_partner_id, h.initiated_by,
                  h.ended_at IS NOT NULL AS "ended!"
             FROM huddle_sessions h
            WHERE h.id = $1
              AND EXISTS(SELECT 1 FROM workspace_members wm
                          WHERE wm.workspace_id = h.workspace_id AND wm.user_id = $2)
              AND (
                  (h.channel_id IS NOT NULL AND EXISTS(
                      SELECT 1 FROM channel_members cm
                       WHERE cm.channel_id = h.channel_id AND cm.user_id = $2))
                  OR (h.channel_id IS NULL AND $2 IN (h.initiated_by, h.dm_partner_id))
                  OR EXISTS(SELECT 1 FROM huddle_invites i
                             WHERE i.huddle_id = h.id AND i.user_id = $2)
              )"#,
        huddle_id,
        user_id
    )
    .fetch_optional(db)
    .await
}

pub async fn may_join_huddle(db: &PgPool, huddle_id: Uuid, user_id: Uuid) -> sqlx::Result<bool> {
    Ok(huddle_seat(db, huddle_id, user_id)
        .await?
        .is_some_and(|seat| !seat.ended))
}
