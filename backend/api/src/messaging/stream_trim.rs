use std::sync::{Arc, LazyLock};
use std::time::Duration;

use redis::aio::ConnectionManager;
use tracing::{info, warn};

use super::stream_backlog::{backlogs_of, stream_keys};
use super::stream_group::STREAM_INDEX_KEY;
use crate::state::AppState;

const INTERVAL: Duration = Duration::from_secs(15 * 60);
const MAX_AGE: chrono::Duration = chrono::Duration::hours(1);
pub const MAX_HELD: chrono::Duration = chrono::Duration::hours(24);

static TRIM: LazyLock<redis::Script> = LazyLock::new(|| {
    redis::Script::new(
        r"
        redis.call('XTRIM', KEYS[1], 'MINID', '~', ARGV[1])
        if redis.call('XLEN', KEYS[1]) == 0 then
            redis.call('SREM', KEYS[2], KEYS[1])
        end
        ",
    )
});

pub async fn start_stream_trimmer(state: Arc<AppState>) {
    info!("Stream trimmer started");

    loop {
        tokio::time::sleep(INTERVAL).await;
        trim_streams(&state, chrono::Utc::now()).await;
        if let Err(e) = state
            .notification_repo
            .forget_deliveries(MAX_HELD * 2)
            .await
        {
            warn!("Stream trimmer: failed to prune notification deliveries: {e}");
        }
    }
}

pub async fn trim_streams(state: &AppState, now: chrono::DateTime<chrono::Utc>) {
    let mut conn = state.redis.clone();
    let keys = match stream_keys(&mut conn).await {
        Ok(keys) => keys,
        Err(e) => {
            warn!("Stream trimmer: failed to list streams: {e}");
            return;
        }
    };
    for key in keys {
        if let Err(e) = trim_stream(&mut conn, &key, now).await {
            warn!("Stream trimmer: failed to trim {key}: {e}");
        }
    }
}

pub async fn trim_stream(
    conn: &mut ConnectionManager,
    key: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> redis::RedisResult<()> {
    let oldest_unhandled = backlogs_of(conn, key)
        .await?
        .into_values()
        .filter_map(|backlog| backlog.oldest_ms)
        .min();
    let cutoff = keep_from(now, oldest_unhandled);
    TRIM.key(key)
        .key(STREAM_INDEX_KEY)
        .arg(cutoff)
        .invoke_async(conn)
        .await
}

fn keep_from(now: chrono::DateTime<chrono::Utc>, oldest_unhandled: Option<i64>) -> i64 {
    let by_age = (now - MAX_AGE).timestamp_millis();
    let longest_held = (now - MAX_HELD).timestamp_millis();
    oldest_unhandled.map_or(by_age, |oldest| oldest.clamp(longest_held, by_age))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stream_keeps_an_hour_and_whatever_a_consumer_still_owes() {
        let now = chrono::Utc::now();
        let ago = |hours| (now - chrono::Duration::hours(hours)).timestamp_millis();

        assert_eq!(keep_from(now, None), ago(1));
        assert_eq!(keep_from(now, Some(now.timestamp_millis())), ago(1));
        assert_eq!(keep_from(now, Some(ago(5))), ago(5));
        assert_eq!(keep_from(now, Some(ago(48))), ago(24));
    }
}
