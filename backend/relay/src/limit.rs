use std::time::{Duration, Instant};

use dashmap::DashMap;

pub struct Limiter {
    most: u64,
    window: Duration,
    counts: DashMap<String, (Instant, u64)>,
}

impl Limiter {
    pub fn new(most: u64, window: Duration) -> Self {
        Self {
            most,
            window,
            counts: DashMap::new(),
        }
    }

    pub fn allow(&self, server: &str) -> Result<(), Duration> {
        let now = Instant::now();
        let mut entry = self.counts.entry(server.to_string()).or_insert((now, 0));
        let (started, count) = &mut *entry;
        if now.duration_since(*started) >= self.window {
            *started = now;
            *count = 0;
        }
        if *count >= self.most {
            return Err(self.window.saturating_sub(now.duration_since(*started)));
        }
        *count += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_server_has_its_own_budget() {
        let limiter = Limiter::new(2, Duration::from_secs(60));
        assert!(limiter.allow("a").is_ok());
        assert!(limiter.allow("a").is_ok());
        let wait = limiter.allow("a").unwrap_err();
        assert!(wait <= Duration::from_secs(60) && wait > Duration::from_secs(58));
        assert!(limiter.allow("b").is_ok());
    }

    #[test]
    fn the_budget_comes_back_after_the_window() {
        let limiter = Limiter::new(1, Duration::from_millis(20));
        assert!(limiter.allow("a").is_ok());
        assert!(limiter.allow("a").is_err());
        std::thread::sleep(Duration::from_millis(25));
        assert!(limiter.allow("a").is_ok());
    }
}
