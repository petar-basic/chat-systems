use std::sync::Arc;
use std::time::Duration;

use tracing::{info, warn};

use super::service;
use crate::state::AppState;

const CHECK_EVERY: Duration = Duration::from_secs(15);
pub const JOIN_GRACE: Duration = Duration::from_secs(120);
const END_PER_RUN: i64 = 100;

pub async fn start(state: Arc<AppState>) {
    info!("Huddle expiry started");
    loop {
        tokio::time::sleep(CHECK_EVERY).await;
        run(&state).await;
    }
}

pub async fn run(state: &AppState) {
    let unjoined = match state
        .huddle_repo
        .list_unjoined(JOIN_GRACE.as_secs_f64(), END_PER_RUN)
        .await
    {
        Ok(unjoined) => unjoined,
        Err(e) => {
            warn!("could not look for huddles nobody joined: {e}");
            return;
        }
    };

    let mut ended = 0;
    for huddle_id in unjoined {
        match service::end_if_empty(state, huddle_id).await {
            Ok(true) => ended += 1,
            Ok(false) => {}
            Err(e) => warn!(%huddle_id, "could not end a huddle nobody joined: {e}"),
        }
    }
    if ended > 0 {
        info!(ended, "Ended huddles nobody joined");
    }
}
