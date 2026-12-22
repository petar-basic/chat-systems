pub mod admin;
pub mod analytics;
pub mod app_directory;
pub mod app_events;
pub mod app_home;
pub mod app_origin;
pub mod app_shortcuts;
pub mod app_unfurls;
pub mod app_workflow_steps;
pub mod audit;
pub mod auth;
pub mod authz;
pub mod blocks;
pub mod bots;
pub mod calendars;
pub mod channel_context;
pub mod channel_integrations;
pub mod client_version;
pub mod commands;
pub mod config;
pub mod conversations;
pub mod custom_responses;
pub mod drafts;
pub mod dto;
pub mod email;
pub mod emoji;
pub mod export;
pub mod files;
pub mod gifs;
pub mod groups;
pub mod guests;
pub mod health;
pub mod hooks;
pub mod huddle;
pub mod integrations;
pub mod interactions;
pub mod invite_requests;
pub mod later;
pub mod lists;
pub mod messaging;
pub mod metrics;
pub mod middleware;
pub mod net;
pub mod notifications;
pub mod openapi;
pub mod pagination;
pub mod polls;
pub mod presence;
pub mod profile;
pub mod profile_fields;
pub mod push;
pub mod rate_limit;
pub mod retention;
pub mod scheduled;
pub mod scim;
pub mod sealed;
pub mod search;
pub mod searches;
pub mod sessions;
pub mod setup;
pub mod sidebar;
pub mod slack_import;
pub mod state;
pub mod threads;
pub mod workflows;
pub mod workspace;
pub mod workspace_bots;

#[cfg(test)]
mod http_tests;

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::DefaultBodyLimit;
use axum::Extension;
use axum::Router;
use backon::{ExponentialBuilder, Retryable};
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use tower_http::compression::CompressionLayer;
use tower_http::request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer};
use tower_http::timeout::TimeoutLayer;
use tower_http::trace::TraceLayer;
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

use crate::auth::repo::UserRepo;
use crate::auth::service::AuthService;
use crate::config::AppConfig;
use crate::conversations::repo::ConversationRepo;
use crate::files::repo::FileRepo;
use crate::files::storage::FileStorage;
use crate::hooks::repo::HookRepo;
use crate::huddle::repo::HuddleRepo;
use crate::messaging::publisher::EventPublisher;
use crate::messaging::repo::MessageRepo;
use crate::middleware::{RevocationStore, SessionVerifier};
use crate::notifications::repo::NotificationRepo;
use crate::state::AppState;
use crate::workspace::repo::WorkspaceRepo;
use crate::workspace::service::WorkspaceService;

pub fn init_tracing() {
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
}

pub async fn connect_pool(config: &AppConfig) -> anyhow::Result<PgPool> {
    let pool = PgPoolOptions::new()
        .max_connections(config.pg_pool_max)
        .connect(&config.database_url)
        .await?;
    info!("Connected to database");
    Ok(pool)
}

pub async fn build_state(pool: PgPool, config: AppConfig) -> anyhow::Result<Arc<AppState>> {
    let redis_client = redis::Client::open(config.redis_url.as_str())?;
    let redis_conn = redis::aio::ConnectionManager::new(redis_client).await?;

    let file_storage = FileStorage::from_config(&config).await?;

    let auth_service = AuthService::new(UserRepo::new(pool.clone()), config.clone());
    let workspace_service = WorkspaceService::new(WorkspaceRepo::new(pool.clone()), config.clone());
    let message_repo = MessageRepo::new(pool.clone());
    let publisher = EventPublisher::new(redis_conn.clone(), pool.clone());
    let file_repo = FileRepo::new(pool.clone());
    let hook_repo = HookRepo::new(pool.clone());
    let command_repo = commands::repo::CommandRepo::new(pool.clone());
    let bot_repo = bots::repo::BotRepo::new(pool.clone());
    let app_event_repo = app_events::repo::AppEventRepo::new(pool.clone());
    let interaction_repo = interactions::repo::InteractionRepo::new(pool.clone());
    let app_shortcut_repo = app_shortcuts::repo::AppShortcutRepo::new(pool.clone());
    let app_workflow_step_repo = app_workflow_steps::repo::AppWorkflowStepRepo::new(pool.clone());
    let app_unfurl_repo = app_unfurls::repo::AppUnfurlRepo::new(pool.clone());
    let app_home_repo = app_home::repo::AppHomeRepo::new(pool.clone());
    let app_directory_repo = app_directory::repo::AppDirectoryRepo::new(pool.clone());
    let notification_repo = NotificationRepo::new(pool.clone());
    let conversation_repo = ConversationRepo::new(pool.clone());
    let later_repo = later::repo::LaterRepo::new(pool.clone());
    let draft_repo = drafts::repo::DraftRepo::new(pool.clone());
    let search_repo = searches::repo::SearchRepo::new(pool.clone());
    let guest_repo = guests::repo::GuestRepo::new(pool.clone());
    let invite_request_repo = invite_requests::repo::InviteRequestRepo::new(pool.clone());
    let profile_field_repo = profile_fields::repo::ProfileFieldRepo::new(pool.clone());
    let custom_response_repo = custom_responses::repo::CustomResponseRepo::new(pool.clone());
    let workspace_bot_repo = workspace_bots::repo::WorkspaceBotRepo::new(pool.clone());
    let block_repo = blocks::repo::BlockRepo::new(pool.clone());
    let poll_repo = polls::repo::PollRepo::new(pool.clone());
    let list_repo = lists::repo::ListRepo::new(pool.clone());
    let thread_repo = threads::repo::ThreadRepo::new(pool.clone());
    let sidebar_repo = sidebar::repo::SidebarRepo::new(pool.clone());
    let integration_repo = integrations::repo::IntegrationRepo::new(pool.clone());
    let calendar_repo = calendars::repo::CalendarRepo::new(pool.clone());
    let slack_import_repo = slack_import::repo::SlackImportRepo::new(pool.clone());
    let scheduled_repo = scheduled::repo::ScheduledRepo::new(pool.clone());
    let retention_repo = retention::repo::RetentionRepo::new(pool.clone());
    let export_repo = export::repo::ExportRepo::new(pool.clone());
    let totp_repo = auth::totp_repo::TotpRepo::new(pool.clone());
    let passkey_repo = auth::passkey_repo::PasskeyRepo::new(pool.clone());
    let email_code_repo = auth::email_code_repo::EmailCodeRepo::new(pool.clone());
    let instance_settings_repo = admin::settings_repo::InstanceSettingsRepo::new(pool.clone());
    let analytics_repo = analytics::repo::AnalyticsRepo::new(pool.clone());
    let scim_repo = crate::scim::repo::ScimRepo::new(pool.clone());
    let setup_repo = crate::setup::repo::SetupRepo::new(pool.clone());
    let push_repo = crate::push::repo::PushRepo::new(pool.clone());
    let emoji_repo = crate::emoji::repo::EmojiRepo::new(pool.clone());
    let profile_repo = crate::profile::repo::ProfileRepo::new(pool.clone());
    let group_repo = crate::groups::repo::GroupRepo::new(pool.clone());
    let workflow_repo = workflows::repo::WorkflowRepo::new(pool.clone());
    let push_sender = crate::push::sender::PushSender::new(
        push_repo.clone(),
        crate::push::sender::VapidKeys {
            public_key: config.vapid_public_key.clone(),
            private_key: config.vapid_private_key.clone(),
            subject: config.vapid_subject.clone(),
        },
        crate::push::relay::RelayTarget {
            url: config.push_relay_url.clone(),
            key: config.push_relay_key.clone(),
        },
    );
    let huddle_repo = HuddleRepo::new(pool.clone());

    Ok(Arc::new(AppState {
        config,
        pool,
        redis: redis_conn,
        auth_service,
        workspace_service,
        message_repo,
        publisher,
        file_repo,
        file_storage,
        hook_repo,
        command_repo,
        bot_repo,
        app_event_repo,
        interaction_repo,
        app_shortcut_repo,
        app_workflow_step_repo,
        app_unfurl_repo,
        app_home_repo,
        app_directory_repo,
        notification_repo,
        conversation_repo,
        later_repo,
        draft_repo,
        search_repo,
        guest_repo,
        invite_request_repo,
        profile_field_repo,
        custom_response_repo,
        workspace_bot_repo,
        block_repo,
        poll_repo,
        list_repo,
        thread_repo,
        sidebar_repo,
        integration_repo,
        calendar_repo,
        slack_import_repo,
        scheduled_repo,
        retention_repo,
        export_repo,
        totp_repo,
        passkey_repo,
        email_code_repo,
        instance_settings_repo,
        analytics_repo,
        scim_repo,
        setup_repo,
        push_repo,
        push_sender,
        emoji_repo,
        profile_repo,
        group_repo,
        huddle_repo,
        workflow_repo,
    }))
}

pub fn build_app(state: Arc<AppState>) -> Router {
    let verifier = state.config.jwt_keys.verifying().clone();
    let cors_origins = state.config.cors_origins.clone();
    let app_origins = state.config.app_origins.clone();
    let revocation = RevocationStore(state.redis.clone());

    let (typed_routes, _) = openapi::typed_routes().split_for_parts();
    let (public_routes, _) = openapi::public_routes().split_for_parts();

    let api = Router::new()
        .merge(public_routes.with_state(state.clone()))
        .merge(protected(state.clone(), typed_routes))
        .merge(
            files::routes::download_router()
                .layer(axum::middleware::from_fn(middleware::media_or_session))
                .with_state(state.clone()),
        )
        .merge(export::routes::download_router().with_state(state.clone()))
        .merge(auth::oidc_routes::router(state.clone()))
        .merge(scim::routes::router(state.clone()))
        .layer(axum::middleware::from_fn(
            client_version::refuse_old_clients,
        ));

    Router::new()
        .nest(shared_common::paths::API_V1, api)
        .merge(health::router(state.clone()))
        .merge(openapi::router())
        .layer(axum::middleware::from_fn(metrics::track_metrics))
        .layer(Extension(revocation))
        .layer(Extension(state.bot_repo.clone()))
        .layer(Extension(state.auth_service.repo().clone()))
        .layer(Extension(SessionVerifier(verifier)))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            app_origin::tokens_not_cookies,
        ))
        .layer(shared_common::cors::cors_layer(
            &cors_origins,
            &app_origins,
            app_origin::app_may_call,
        ))
        .layer(CompressionLayer::new())
        .layer(DefaultBodyLimit::max(1024 * 1024))
        .layer(TimeoutLayer::with_status_code(
            axum::http::StatusCode::REQUEST_TIMEOUT,
            Duration::from_secs(30),
        ))
        .layer(TraceLayer::new_for_http())
        .layer(PropagateRequestIdLayer::x_request_id())
        .layer(SetRequestIdLayer::x_request_id(MakeRequestUuid))
}

/// Authentication and the write rate limit belong together: a limit you have to
/// remember to add is a limit that will be missing on the next feature. Every
/// feature router goes through here.
pub fn protected(state: Arc<AppState>, routes: Router<Arc<AppState>>) -> Router {
    routes
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            bots::audit_bot_writes,
        ))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            rate_limit::write_rate_limit,
        ))
        .layer(axum::middleware::from_fn(middleware::auth_middleware))
        .with_state(state)
}

pub async fn supervise<F, Fut>(name: &str, consumer: F)
where
    F: Fn() -> Fut,
    Fut: Future<Output = ()>,
{
    let restarts = ExponentialBuilder::default()
        .with_min_delay(Duration::from_secs(1))
        .with_max_delay(Duration::from_secs(30))
        .with_jitter()
        .without_max_times();

    let _ = (|| async {
        consumer().await;
        Err::<(), ()>(())
    })
    .retry(restarts)
    .notify(|_, delay| {
        warn!(
            "background task '{}' exited; restarting in {:?}",
            name, delay
        );
    })
    .await;
}

pub async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("failed to install Ctrl-C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("failed to install SIGTERM handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }

    info!("shutdown signal received, draining connections");
}
