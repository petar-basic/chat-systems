use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

#[derive(Debug, Clone, serde::Serialize)]
pub struct PushSubscription {
    pub id: Uuid,
    pub user_id: Uuid,
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
    pub user_agent: Option<String>,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone)]
pub struct PushDevice {
    pub id: Uuid,
    pub user_id: Uuid,
    pub platform: String,
    pub token: String,
    pub voip_token: Option<String>,
    pub key_id: String,
    pub p256dh: String,
    pub auth: String,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
}

pub struct NewDevice<'a> {
    pub platform: &'a str,
    pub token: &'a str,
    pub voip_token: Option<&'a str>,
    pub key_id: &'a str,
    pub p256dh: &'a str,
    pub auth: &'a str,
}

#[derive(Clone)]
pub struct PushRepo {
    pool: PgPool,
}

impl PushRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// Keyed on the endpoint, because that is what identifies a browser to the
    /// push service. A browser that rotates its keys and re-subscribes keeps one
    /// row; inserting a second would mean every notification going out twice.
    pub async fn upsert(
        &self,
        user_id: Uuid,
        endpoint: &str,
        p256dh: &str,
        auth: &str,
        user_agent: Option<&str>,
    ) -> sqlx::Result<PushSubscription> {
        sqlx::query_as!(
            PushSubscription,
            r"
            INSERT INTO push_subscriptions (user_id, endpoint, p256dh, auth, user_agent)
            VALUES ($1, $2, $3, $4, $5)
            ON CONFLICT (endpoint) DO UPDATE SET
                user_id = EXCLUDED.user_id,
                p256dh = EXCLUDED.p256dh,
                auth = EXCLUDED.auth,
                user_agent = EXCLUDED.user_agent
            RETURNING id, user_id, endpoint, p256dh, auth, user_agent, created_at, last_used_at
            ",
            user_id,
            endpoint,
            p256dh,
            auth,
            user_agent
        )
        .fetch_one(&self.pool)
        .await
    }

    pub async fn list_for_user(&self, user_id: Uuid) -> sqlx::Result<Vec<PushSubscription>> {
        sqlx::query_as!(
            PushSubscription,
            "SELECT id, user_id, endpoint, p256dh, auth, user_agent, created_at, last_used_at
               FROM push_subscriptions WHERE user_id = $1 ORDER BY created_at",
            user_id
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn delete(&self, user_id: Uuid, endpoint: &str) -> sqlx::Result<bool> {
        let deleted = sqlx::query!(
            "DELETE FROM push_subscriptions WHERE user_id = $1 AND endpoint = $2",
            user_id,
            endpoint
        )
        .execute(&self.pool)
        .await?;
        Ok(deleted.rows_affected() == 1)
    }

    /// A subscription the push service has declared dead. `410 Gone` is the only
    /// reliable signal there is -- a browser that is merely closed looks
    /// identical to one that has been uninstalled.
    pub async fn delete_by_endpoint(&self, endpoint: &str) -> sqlx::Result<()> {
        sqlx::query!(
            "DELETE FROM push_subscriptions WHERE endpoint = $1",
            endpoint
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn touch(&self, id: Uuid) {
        let _ = sqlx::query!(
            "UPDATE push_subscriptions SET last_used_at = NOW() WHERE id = $1",
            id
        )
        .execute(&self.pool)
        .await;
    }

    pub async fn upsert_device(
        &self,
        user_id: Uuid,
        device: &NewDevice<'_>,
    ) -> sqlx::Result<PushDevice> {
        sqlx::query_as!(
            PushDevice,
            r"
            INSERT INTO push_devices (user_id, platform, token, voip_token, key_id, p256dh, auth)
            VALUES ($1, $2, $3, $4, $5, $6, $7)
            ON CONFLICT (token) DO UPDATE SET
                user_id = EXCLUDED.user_id,
                platform = EXCLUDED.platform,
                voip_token = EXCLUDED.voip_token,
                key_id = EXCLUDED.key_id,
                p256dh = EXCLUDED.p256dh,
                auth = EXCLUDED.auth
            RETURNING id, user_id, platform, token, voip_token, key_id, p256dh, auth,
                      created_at, last_used_at
            ",
            user_id,
            device.platform,
            device.token,
            device.voip_token,
            device.key_id,
            device.p256dh,
            device.auth
        )
        .fetch_one(&self.pool)
        .await
    }

    pub async fn list_devices_for_user(&self, user_id: Uuid) -> sqlx::Result<Vec<PushDevice>> {
        sqlx::query_as!(
            PushDevice,
            "SELECT id, user_id, platform, token, voip_token, key_id, p256dh, auth,
                    created_at, last_used_at
               FROM push_devices WHERE user_id = $1 ORDER BY created_at",
            user_id
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn delete_device(&self, user_id: Uuid, token: &str) -> sqlx::Result<bool> {
        let deleted = sqlx::query!(
            "DELETE FROM push_devices WHERE user_id = $1 AND token = $2",
            user_id,
            token
        )
        .execute(&self.pool)
        .await?;
        Ok(deleted.rows_affected() == 1)
    }

    pub async fn delete_device_by_id(&self, id: Uuid) -> sqlx::Result<()> {
        sqlx::query!("DELETE FROM push_devices WHERE id = $1", id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn delete_devices_for_user(&self, user_id: Uuid) -> sqlx::Result<u64> {
        let deleted = sqlx::query!("DELETE FROM push_devices WHERE user_id = $1", user_id)
            .execute(&self.pool)
            .await?;
        Ok(deleted.rows_affected())
    }

    pub async fn touch_device(&self, id: Uuid) {
        let _ = sqlx::query!(
            "UPDATE push_devices SET last_used_at = NOW() WHERE id = $1",
            id
        )
        .execute(&self.pool)
        .await;
    }
}
