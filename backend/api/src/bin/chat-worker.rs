use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use tracing::info;

use chat_api::config::AppConfig;
use chat_api::state::AppState;
use chat_api::{
    analytics, app_events, build_state, calendars, connect_pool, custom_responses, email, export,
    guests, health, hooks, huddle, init_tracing, invite_requests, later, messaging, metrics,
    notifications, retention, scheduled, shutdown_signal, slack_import, supervise, workflows,
};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();

    init_tracing();

    let metrics_handle = metrics::install_recorder()?;
    ::metrics::counter!("chat_worker_starts_total").increment(1);

    let config = AppConfig::from_env();
    let port = worker_port();
    let redis_url = config.redis_url.clone();

    let pool = connect_pool(&config).await?;
    let state = build_state(pool, config).await?;

    info!("chat-worker starting background consumers");

    spawn_consumers(&state, &redis_url);

    {
        let digest_state = state.clone();
        tokio::spawn(async move {
            supervise("mention_email_digest", || {
                let digest_state = digest_state.clone();
                async move {
                    notifications::email::start_digest_job(digest_state).await;
                }
            })
            .await;
        });
    }

    {
        let backfill_state = state.clone();
        tokio::spawn(async move {
            chat_api::search::backfill(&backfill_state).await;
        });
    }

    {
        let analytics_state = state.clone();
        tokio::spawn(async move {
            analytics::backfill(&analytics_state).await;
        });
    }

    {
        let photo_state = state.clone();
        tokio::spawn(async move {
            chat_api::profile::avatar::migrate(&photo_state).await;
            chat_api::workspace::icon::migrate(&photo_state).await;
        });
    }

    let app = Router::new()
        .merge(health::router(state.clone()))
        .merge(metrics::router(metrics_handle));

    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    info!("chat-worker listening on {}", addr);

    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    Ok(())
}

/// Defaults to 3005 rather than the shared `PORT` default of 3000 so the
/// documented three-terminal dev workflow does not collide with chat-api.
fn worker_port() -> u16 {
    std::env::var("WORKER_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .or_else(|| std::env::var("PORT").ok().and_then(|v| v.parse().ok()))
        .unwrap_or(3005)
}

fn spawn_consumers(state: &Arc<AppState>, redis_url: &str) {
    let notif_repo = Arc::new(state.notification_repo.clone());

    {
        let redis_url = redis_url.to_string();
        let hook_state = state.clone();
        tokio::spawn(async move {
            supervise("hook_consumer", || {
                let redis_url = redis_url.clone();
                let hook_state = hook_state.clone();
                async move {
                    hooks::executor::start_hook_consumer(&redis_url, hook_state).await;
                }
            })
            .await;
        });
    }

    {
        let redis_url = redis_url.to_string();
        let app_event_state = state.clone();
        tokio::spawn(async move {
            supervise("app_event_consumer", || {
                let redis_url = redis_url.clone();
                let app_event_state = app_event_state.clone();
                async move {
                    app_events::consumer::start_consumer(&redis_url, app_event_state).await;
                }
            })
            .await;
        });
    }

    {
        let sender_state = state.clone();
        tokio::spawn(async move {
            supervise("app_event_sender", || {
                let sender_state = sender_state.clone();
                async move {
                    app_events::sender::start_sender(sender_state).await;
                }
            })
            .await;
        });
    }

    {
        let calendar_state = state.clone();
        tokio::spawn(async move {
            supervise("calendar_worker", || {
                let calendar_state = calendar_state.clone();
                async move {
                    calendars::worker::start(calendar_state).await;
                }
            })
            .await;
        });
    }

    {
        let reminder_state = state.clone();
        tokio::spawn(async move {
            supervise("reminder_checker", || {
                let reminder_state = reminder_state.clone();
                async move {
                    later::reminders::start_checker(reminder_state).await;
                }
            })
            .await;
        });
    }

    {
        let guest_state = state.clone();
        tokio::spawn(async move {
            supervise("guest_expiry", || {
                let guest_state = guest_state.clone();
                async move {
                    guests::expiry::start(guest_state).await;
                }
            })
            .await;
        });
    }

    {
        let request_state = state.clone();
        tokio::spawn(async move {
            supervise("invite_request_expiry", || {
                let request_state = request_state.clone();
                async move {
                    invite_requests::expiry::start(request_state).await;
                }
            })
            .await;
        });
    }

    {
        let reconciler_state = state.clone();
        tokio::spawn(async move {
            supervise("unread_reconciler", || {
                let reconciler_state = reconciler_state.clone();
                async move {
                    messaging::reconcile::start_unread_reconciler(reconciler_state).await;
                }
            })
            .await;
        });
    }

    {
        let backlog_state = state.clone();
        tokio::spawn(async move {
            supervise("stream_backlog_reporter", || {
                let backlog_state = backlog_state.clone();
                async move {
                    messaging::stream_backlog::start_reporter(backlog_state).await;
                }
            })
            .await;
        });
    }

    {
        let trimmer_state = state.clone();
        tokio::spawn(async move {
            supervise("stream_trimmer", || {
                let trimmer_state = trimmer_state.clone();
                async move {
                    messaging::stream_trim::start_stream_trimmer(trimmer_state).await;
                }
            })
            .await;
        });
    }

    {
        let relay_state = state.clone();
        tokio::spawn(async move {
            supervise("event_outbox_relay", || {
                let relay_state = relay_state.clone();
                async move {
                    messaging::outbox::start_relay(relay_state).await;
                }
            })
            .await;
        });
    }

    {
        let outbox_state = state.clone();
        tokio::spawn(async move {
            supervise("email_outbox", || {
                let outbox_state = outbox_state.clone();
                async move {
                    email::outbox::start_outbox_worker(outbox_state).await;
                }
            })
            .await;
        });
    }

    {
        let export_state = state.clone();
        tokio::spawn(async move {
            supervise("export_worker", || {
                let export_state = export_state.clone();
                async move {
                    export::job::start_export_worker(export_state).await;
                }
            })
            .await;
        });
    }

    {
        let import_state = state.clone();
        tokio::spawn(async move {
            supervise("slack_import_worker", || {
                let import_state = import_state.clone();
                async move {
                    slack_import::job::start_import_worker(import_state).await;
                }
            })
            .await;
        });
    }

    {
        let retention_state = state.clone();
        tokio::spawn(async move {
            supervise("retention_job", || {
                let retention_state = retention_state.clone();
                async move {
                    retention::job::start_retention_job(retention_state).await;
                }
            })
            .await;
        });
    }

    {
        let sweeper_state = state.clone();
        tokio::spawn(async move {
            supervise("draft_sweeper", || {
                let sweeper_state = sweeper_state.clone();
                async move {
                    chat_api::files::service::start_draft_sweeper(sweeper_state).await;
                }
            })
            .await;
        });
    }

    {
        let extractor_state = state.clone();
        tokio::spawn(async move {
            supervise("file_text_extractor", || {
                let extractor_state = extractor_state.clone();
                async move {
                    chat_api::files::extractor::start_text_extractor(extractor_state).await;
                }
            })
            .await;
        });
    }

    {
        let retrier_state = state.clone();
        tokio::spawn(async move {
            supervise("command_retrier", || {
                let retrier_state = retrier_state.clone();
                async move {
                    chat_api::commands::delivery::start_retrier(retrier_state).await;
                }
            })
            .await;
        });
    }

    {
        let dispatcher_state = state.clone();
        tokio::spawn(async move {
            supervise("scheduled_dispatcher", || {
                let dispatcher_state = dispatcher_state.clone();
                async move {
                    scheduled::executor::start_dispatcher(dispatcher_state).await;
                }
            })
            .await;
        });
    }

    {
        let runner_state = state.clone();
        tokio::spawn(async move {
            supervise("workflow_runner", || {
                let runner_state = runner_state.clone();
                async move {
                    workflows::runner::start_runner(runner_state).await;
                }
            })
            .await;
        });
    }

    {
        let listener_state = state.clone();
        tokio::spawn(async move {
            supervise("workflow_listener", || {
                let listener_state = listener_state.clone();
                async move {
                    workflows::listener::start_listener(listener_state).await;
                }
            })
            .await;
        });
    }

    {
        let responses_state = state.clone();
        tokio::spawn(async move {
            supervise("custom_responses_consumer", || {
                let responses_state = responses_state.clone();
                async move {
                    custom_responses::consumer::start_consumer(responses_state).await;
                }
            })
            .await;
        });
    }

    {
        let redis_url = redis_url.to_string();
        let notif_repo = notif_repo.clone();
        let push = Arc::new(state.push_sender.clone());
        let consumer_state = state.clone();
        tokio::spawn(async move {
            supervise("notification_consumer", || {
                let redis_url = redis_url.clone();
                let notif_repo = notif_repo.clone();
                let push_sender = push.clone();
                let state = consumer_state.clone();
                async move {
                    notifications::consumer::start_consumer(
                        &redis_url,
                        state,
                        notif_repo,
                        push_sender,
                    )
                    .await;
                }
            })
            .await;
        });
    }

    {
        let redis_url = redis_url.to_string();
        let unfurl_state = state.clone();
        tokio::spawn(async move {
            supervise("unfurl_consumer", || {
                let redis_url = redis_url.clone();
                let unfurl_state = unfurl_state.clone();
                async move {
                    messaging::unfurl::consumer::start_unfurl_consumer(&redis_url, unfurl_state)
                        .await;
                }
            })
            .await;
        });
    }

    {
        let huddle_state = state.clone();
        tokio::spawn(async move {
            supervise("huddle_consumer", || {
                let huddle_state = huddle_state.clone();
                async move {
                    huddle::consumer::start_consumer(huddle_state).await;
                }
            })
            .await;
        });
    }

    {
        let expiry_state = state.clone();
        tokio::spawn(async move {
            supervise("huddle_expiry", || {
                let expiry_state = expiry_state.clone();
                async move {
                    huddle::expiry::start(expiry_state).await;
                }
            })
            .await;
        });
    }

    {
        let redis_url = redis_url.to_string();
        let analytics_repo = Arc::new(state.analytics_repo.clone());
        tokio::spawn(async move {
            supervise("analytics_consumer", || {
                let redis_url = redis_url.clone();
                let analytics_repo = analytics_repo.clone();
                async move {
                    analytics::start_consumer(&redis_url, analytics_repo).await;
                }
            })
            .await;
        });
    }
}
