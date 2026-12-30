use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use redis::aio::ConnectionManager;
use redis::streams::{StreamInfoGroupsReply, StreamPendingReply, StreamRangeReply};
use redis::AsyncCommands;
use tracing::{info, warn};

use super::stream_group::{CONSUMER_GROUPS, STREAM_INDEX_KEY};
use crate::state::AppState;

const REPORT_EVERY: Duration = Duration::from_secs(30);

static COUNT_AFTER: LazyLock<redis::Script> = LazyLock::new(|| {
    redis::Script::new("return #redis.call('XRANGE', KEYS[1], '(' .. ARGV[1], '+')")
});

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Backlog {
    pub waiting: usize,
    pub pending: usize,
    pub oldest_ms: Option<i64>,
}

impl Backlog {
    fn add(&mut self, other: Self) {
        self.waiting += other.waiting;
        self.pending += other.pending;
        self.oldest_ms = earliest(self.oldest_ms, other.oldest_ms);
    }
}

fn earliest(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    a.into_iter().chain(b).min()
}

fn millis_of(stream_id: &str) -> Option<i64> {
    stream_id.split_once('-')?.0.parse().ok()
}

pub async fn stream_keys(conn: &mut ConnectionManager) -> redis::RedisResult<Vec<String>> {
    conn.smembers(STREAM_INDEX_KEY).await
}

pub async fn backlogs_of(
    conn: &mut ConnectionManager,
    key: &str,
) -> redis::RedisResult<HashMap<&'static str, Backlog>> {
    if !conn.exists::<_, bool>(key).await? {
        return Ok(HashMap::new());
    }
    let joined: StreamInfoGroupsReply = conn.xinfo_groups(key).await?;
    let mut backlogs = HashMap::with_capacity(CONSUMER_GROUPS.len());
    for group in CONSUMER_GROUPS {
        let reached = joined.groups.iter().find(|known| known.name == group);
        let backlog = match reached {
            Some(reached) => {
                let unread =
                    first_after(conn, key, &format!("({}", reached.last_delivered_id)).await?;
                Backlog {
                    waiting: match (unread, reached.lag) {
                        (None, _) => 0,
                        (Some(_), Some(lag)) => lag,
                        (Some(_), None) => {
                            count_after(conn, key, &reached.last_delivered_id).await?
                        }
                    },
                    pending: reached.pending,
                    oldest_ms: earliest(oldest_pending(conn, key, group).await?, unread),
                }
            }
            None => Backlog {
                waiting: conn.xlen(key).await?,
                pending: 0,
                oldest_ms: first_after(conn, key, "-").await?,
            },
        };
        backlogs.insert(group, backlog);
    }
    Ok(backlogs)
}

async fn oldest_pending(
    conn: &mut ConnectionManager,
    key: &str,
    group: &str,
) -> redis::RedisResult<Option<i64>> {
    Ok(match conn.xpending(key, group).await? {
        StreamPendingReply::Data(pending) => millis_of(&pending.start_id),
        _ => None,
    })
}

async fn count_after(
    conn: &mut ConnectionManager,
    key: &str,
    last_delivered: &str,
) -> redis::RedisResult<usize> {
    COUNT_AFTER
        .key(key)
        .arg(last_delivered)
        .invoke_async(conn)
        .await
}

async fn first_after(
    conn: &mut ConnectionManager,
    key: &str,
    from: &str,
) -> redis::RedisResult<Option<i64>> {
    let first: StreamRangeReply = conn.xrange_count(key, from, "+", 1).await?;
    Ok(first.ids.first().and_then(|entry| millis_of(&entry.id)))
}

pub async fn start_reporter(state: Arc<AppState>) {
    info!("Stream backlog reporter started");
    let mut conn = state.redis.clone();
    loop {
        match backlog_by_group(&mut conn).await {
            Ok(groups) => report(&groups),
            Err(e) => warn!("Stream backlog reporter: failed to read the streams: {e}"),
        }
        tokio::time::sleep(REPORT_EVERY).await;
    }
}

async fn backlog_by_group(
    conn: &mut ConnectionManager,
) -> redis::RedisResult<HashMap<&'static str, Backlog>> {
    let mut groups: HashMap<&'static str, Backlog> = CONSUMER_GROUPS
        .into_iter()
        .map(|group| (group, Backlog::default()))
        .collect();
    for key in stream_keys(conn).await? {
        match backlogs_of(conn, &key).await {
            Ok(backlogs) => {
                for (group, backlog) in backlogs {
                    groups.entry(group).or_default().add(backlog);
                }
            }
            Err(e) => warn!("Stream backlog reporter: failed to read {key}: {e}"),
        }
    }
    Ok(groups)
}

fn report(groups: &HashMap<&'static str, Backlog>) {
    let now = chrono::Utc::now().timestamp_millis();
    for (group, backlog) in groups {
        let age_ms = backlog.oldest_ms.map_or(0, |oldest| (now - oldest).max(0));
        metrics::gauge!("worker_events_waiting", "group" => *group).set(backlog.waiting as f64);
        metrics::gauge!("worker_events_pending", "group" => *group).set(backlog.pending as f64);
        metrics::gauge!("worker_oldest_unhandled_seconds", "group" => *group)
            .set(age_ms as f64 / 1000.0);
    }
}
