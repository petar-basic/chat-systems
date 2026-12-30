use std::sync::Arc;

use axum::extract::{Path, State};
use axum::Json;
use garde::Validate;
use rand::RngExt;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use shared_common::errors::{AppError, AppResult};

use super::models::*;
use super::repo::NewHook;
use crate::audit::{self, AuditAction, AuditEntry, ClientIp};
use crate::authz;
use crate::bots::models::Scope;
use crate::dto::{DataList, StatusResponse};
use crate::messaging::posting::{self, Followers, Kind, Post};
use crate::middleware::AuthUser;
use crate::middleware::PeerAddr;
use crate::state::AppState;
use crate::workspace::models::WorkspaceRole;

pub fn router() -> OpenApiRouter<Arc<AppState>> {
    OpenApiRouter::new()
        .routes(routes!(list_hooked_channels))
        .routes(routes!(list_hooks, create_hook))
        .routes(routes!(get_hook, update_hook, delete_hook))
        .routes(routes!(reveal_hook))
        .routes(routes!(rotate_hook))
}

/// Authenticated by the token in its URL, not a session, so it must not sit
/// behind `auth_middleware`.
pub fn public_router() -> OpenApiRouter<Arc<AppState>> {
    OpenApiRouter::new().routes(routes!(incoming_webhook))
}

fn generate_token() -> String {
    use base64::Engine;
    let mut bytes = [0u8; 24];
    rand::rng().fill(&mut bytes[..]);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

#[utoipa::path(get, path = "/workspaces/{ws_id}/hooks", tag = "hooks", responses((status = 200, body = DataList<Hook>)))]
async fn list_hooks(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Path(ws_id): Path<Uuid>,
) -> AppResult<Json<DataList<Hook>>> {
    authz::require_workspace_role(&state, ws_id, auth.user_id, &WorkspaceRole::Admin).await?;
    let data = state
        .hook_repo
        .list_hooks(ws_id)
        .await?
        .into_iter()
        .map(redacted)
        .collect();
    Ok(Json(DataList { data }))
}

#[utoipa::path(post, path = "/workspaces/{ws_id}/hooks", tag = "hooks", request_body = CreateHookRequest, responses((status = 200, body = Hook)))]
async fn create_hook(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    ip: ClientIp,
    Path(ws_id): Path<Uuid>,
    Json(req): Json<CreateHookRequest>,
) -> AppResult<Json<Hook>> {
    require_hook_role(&state, ws_id, &req.hook_type, auth.user_id).await?;
    req.validate()?;
    if let Some(app_id) = req.app_id {
        require_app_hook(&state, ws_id, app_id, &req.hook_type, auth.user_id).await?;
    }
    let mut config = req.config.unwrap_or(serde_json::json!({}));

    if req.hook_type == HookType::IncomingWebhook {
        let channel_id = bound_channel(&config).ok_or_else(|| {
            AppError::Validation("incoming_webhook requires a channel_id in config".into())
        })?;
        require_hook_channel(&state, ws_id, channel_id, &req.hook_type, auth.user_id).await?;
        if let Some(obj) = config.as_object_mut() {
            obj.insert("token".to_string(), serde_json::json!(generate_token()));
        }
    }

    if req.hook_type == HookType::OutgoingWebhook {
        let url = config
            .get("url")
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                AppError::Validation("outgoing_webhook requires a url in config".into())
            })?
            .to_string();
        let parsed = reqwest::Url::parse(&url)
            .map_err(|e| AppError::Validation(format!("Invalid webhook URL: {e}")))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(AppError::Validation(
                "Webhook URL must be http or https".into(),
            ));
        }

        let channel_ids = parse_channel_ids(&req.hook_type, &config)?;
        for channel_id in &channel_ids {
            require_hook_channel(&state, ws_id, *channel_id, &req.hook_type, auth.user_id).await?;
        }

        if let Some(obj) = config.as_object_mut() {
            if !obj.contains_key("secret") {
                obj.insert("secret".to_string(), serde_json::json!(generate_token()));
            }
        }
    }

    if req.hook_type == HookType::SlashCommand {
        let command = crate::commands::validate_command_name(
            config
                .get("command")
                .and_then(|v| v.as_str())
                .ok_or_else(|| {
                    AppError::Validation("slash_command requires a command in config".into())
                })?,
        )?;

        match config.get("url").and_then(|v| v.as_str()) {
            Some(url) => {
                let parsed = reqwest::Url::parse(url)
                    .map_err(|e| AppError::Validation(format!("Invalid command URL: {e}")))?;
                if !matches!(parsed.scheme(), "http" | "https") {
                    return Err(AppError::Validation(
                        "Command URL must be http or https".into(),
                    ));
                }
            }
            None if req.app_id.is_some() => {}
            None => {
                return Err(AppError::Validation(
                    "slash_command requires a url in config".into(),
                ))
            }
        }

        // Scoped like an outgoing webhook, because it is one: invoking it sends
        // what somebody typed to a third-party URL.
        let channel_ids = parse_channel_ids(&req.hook_type, &config)?;
        for channel_id in &channel_ids {
            require_hook_channel(&state, ws_id, *channel_id, &req.hook_type, auth.user_id).await?;
        }

        if state
            .hook_repo
            .find_slash_command(ws_id, &command)
            .await?
            .is_some()
        {
            return Err(AppError::Conflict(format!(
                "/{command} is already registered in this workspace"
            )));
        }

        if let Some(obj) = config.as_object_mut() {
            obj.insert("command".to_string(), serde_json::json!(command));
            if !obj.contains_key("secret") {
                obj.insert("secret".to_string(), serde_json::json!(generate_token()));
            }
        }
    }

    let hook = state
        .hook_repo
        .create_hook(NewHook {
            workspace_id: ws_id,
            created_by: auth.user_id,
            hook_type: &req.hook_type,
            name: &req.name,
            description: req.description.as_deref(),
            config: &config,
            app_id: req.app_id,
        })
        .await?;

    audit::record(
        &state,
        AuditEntry::new(AuditAction::HookCreated, auth.user_id)
            .workspace(ws_id)
            .resource(hook.id)
            .ip(&ip)
            .details(serde_json::json!({
                "name": hook.name,
                "hook_type": hook.hook_type,
                "channel_ids": config.get("channel_ids"),
            })),
    )
    .await;

    Ok(Json(hook))
}

async fn require_app_hook(
    state: &AppState,
    ws_id: Uuid,
    app_id: Uuid,
    hook_type: &HookType,
    user_id: Uuid,
) -> AppResult<()> {
    authz::require_workspace_role(state, ws_id, user_id, &WorkspaceRole::Admin).await?;
    let app = state
        .bot_repo
        .find(app_id)
        .await?
        .filter(|app| app.workspace_id == ws_id)
        .ok_or_else(|| AppError::Validation("app_id is not an app in this workspace".into()))?;
    if *hook_type == HookType::SlashCommand && !app.scopes.contains(&Scope::Commands) {
        return Err(AppError::Validation(format!(
            "{} needs the commands scope to own a slash command",
            app.name
        )));
    }
    Ok(())
}

async fn require_hook_role(
    state: &AppState,
    ws_id: Uuid,
    hook_type: &HookType,
    user_id: Uuid,
) -> AppResult<()> {
    if *hook_type == HookType::IncomingWebhook {
        authz::require_workspace_member(state, ws_id, user_id).await?;
    } else {
        authz::require_workspace_role(state, ws_id, user_id, &WorkspaceRole::Admin).await?;
    }
    Ok(())
}

async fn require_hook_maker(state: &AppState, hook: &Hook, user_id: Uuid) -> AppResult<()> {
    require_hook_role(state, hook.workspace_id, &hook.hook_type, user_id).await?;
    let channel_ids = match hook.hook_type {
        HookType::IncomingWebhook => bound_channel(&hook.config).into_iter().collect(),
        HookType::OutgoingWebhook | HookType::SlashCommand => {
            parse_channel_ids(&hook.hook_type, &hook.config)?
        }
    };
    for channel_id in channel_ids {
        require_hook_channel(
            state,
            hook.workspace_id,
            channel_id,
            &hook.hook_type,
            user_id,
        )
        .await?;
    }
    Ok(())
}

async fn require_hook_channel(
    state: &AppState,
    ws_id: Uuid,
    channel_id: Uuid,
    hook_type: &HookType,
    user_id: Uuid,
) -> AppResult<()> {
    let channel = authz::find_channel(state, channel_id).await?;
    if channel.workspace_id != ws_id {
        return Err(AppError::Validation(
            "channel does not belong to this workspace".into(),
        ));
    }
    authz::require_channel_hook_manager(state, hook_type, &channel, user_id).await
}

fn bound_channel(config: &serde_json::Value) -> Option<Uuid> {
    config
        .get("channel_id")
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse::<Uuid>().ok())
}

fn parse_channel_ids(hook_type: &HookType, config: &serde_json::Value) -> AppResult<Vec<Uuid>> {
    let raw = config
        .get("channel_ids")
        .and_then(|v| v.as_array())
        .filter(|ids| !ids.is_empty())
        .ok_or_else(|| {
            AppError::Validation(format!(
                "{} requires a non-empty channel_ids array in config",
                hook_type.as_str()
            ))
        })?;
    raw.iter()
        .map(|v| {
            v.as_str()
                .and_then(|s| s.parse::<Uuid>().ok())
                .ok_or_else(|| {
                    AppError::Validation("channel_ids must be an array of channel UUIDs".into())
                })
        })
        .collect()
}

#[utoipa::path(get, path = "/workspaces/{ws_id}/hooks/channels", tag = "hooks", responses((status = 200, body = HookedChannels)))]
async fn list_hooked_channels(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Path(ws_id): Path<Uuid>,
) -> AppResult<Json<HookedChannels>> {
    authz::require_workspace_member(&state, ws_id, auth.user_id).await?;
    let channel_ids = state
        .hook_repo
        .channel_ids_with_outgoing_hooks(ws_id)
        .await?;
    Ok(Json(HookedChannels { channel_ids }))
}

#[utoipa::path(get, path = "/hooks/{hook_id}", tag = "hooks", responses((status = 200, body = Hook)))]
async fn get_hook(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Path(hook_id): Path<Uuid>,
) -> AppResult<Json<Hook>> {
    let hook = state
        .hook_repo
        .find_hook_by_id(hook_id)
        .await?
        .ok_or_else(|| AppError::NotFound("Hook not found".into()))?;
    authz::require_workspace_role(
        &state,
        hook.workspace_id,
        auth.user_id,
        &WorkspaceRole::Admin,
    )
    .await?;
    Ok(Json(redacted(hook)))
}

fn redacted(mut hook: Hook) -> Hook {
    redact_secrets(Some(&mut hook.config));
    hook
}

fn secrets_response(state: &AppState, hook: &Hook) -> HookSecrets {
    let incoming_url = hook
        .config
        .get("token")
        .and_then(|v| v.as_str())
        .map(|token| {
            shared_common::paths::api_url(
                &state.config.public_url,
                &format!("/hooks/incoming/{token}"),
            )
        });
    HookSecrets {
        hook_id: hook.id,
        hook_type: hook.hook_type.clone(),
        config: hook.config.clone(),
        incoming_url,
    }
}

async fn require_hook_manager(state: &AppState, hook_id: Uuid, user_id: Uuid) -> AppResult<Hook> {
    let hook = state
        .hook_repo
        .find_hook_by_id(hook_id)
        .await?
        .ok_or_else(|| AppError::NotFound("Hook not found".into()))?;
    let member = authz::require_workspace_member(state, hook.workspace_id, user_id).await?;
    if member.role.has_at_least(&WorkspaceRole::Admin) {
        return Ok(hook);
    }
    let channel_id = bound_channel(&hook.config)
        .ok_or_else(|| AppError::Forbidden("Requires at least Admin role".into()))?;
    let channel = authz::find_channel(state, channel_id).await?;
    authz::require_channel_hook_manager(state, &hook.hook_type, &channel, user_id).await?;
    Ok(hook)
}

#[utoipa::path(patch, path = "/hooks/{hook_id}", tag = "hooks", request_body = UpdateHookRequest, responses((status = 200, body = EnabledHook)))]
async fn update_hook(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    ip: ClientIp,
    Path(hook_id): Path<Uuid>,
    Json(req): Json<UpdateHookRequest>,
) -> AppResult<Json<EnabledHook>> {
    let hook = state
        .hook_repo
        .find_hook_by_id(hook_id)
        .await?
        .ok_or_else(|| AppError::NotFound("Hook not found".into()))?;
    if !req.is_active {
        return Err(AppError::Validation(
            "A hook is turned off by deleting it".into(),
        ));
    }
    require_hook_maker(&state, &hook, auth.user_id).await?;
    if hook.is_active {
        return Ok(Json(EnabledHook {
            hook: redacted(hook),
            secrets: None,
        }));
    }
    if hook.hook_type == HookType::SlashCommand {
        let command = hook
            .config
            .get("command")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        if state
            .hook_repo
            .find_slash_command(hook.workspace_id, command)
            .await?
            .is_some_and(|other| other.id != hook.id)
        {
            return Err(AppError::Conflict(format!(
                "/{command} is already registered in this workspace"
            )));
        }
    }

    let mut config = hook.config.clone();
    let minted = credential_key(&hook.hook_type);
    if let Some(key) = minted {
        config
            .as_object_mut()
            .ok_or_else(|| AppError::Internal("hook config is not an object".into()))?
            .insert(key.to_string(), serde_json::json!(generate_token()));
    }
    let enabled = state
        .hook_repo
        .enable(hook.id, auth.user_id, &config)
        .await?;
    audit::record(
        &state,
        AuditEntry::new(AuditAction::HookEnabled, auth.user_id)
            .workspace(hook.workspace_id)
            .resource(hook.id)
            .ip(&ip)
            .details(serde_json::json!({
                "name": hook.name,
                "previous_creator": hook.created_by,
                "disabled_reason": hook.disabled_reason,
                "credential": minted,
            })),
    )
    .await;
    let secrets = minted.map(|_| secrets_response(&state, &enabled));
    Ok(Json(EnabledHook {
        hook: redacted(enabled),
        secrets,
    }))
}

fn credential_key(hook_type: &HookType) -> Option<&'static str> {
    match hook_type {
        HookType::IncomingWebhook => Some("token"),
        HookType::OutgoingWebhook => Some("secret"),
        HookType::SlashCommand => None,
    }
}

#[utoipa::path(post, path = "/hooks/{hook_id}/reveal", tag = "hooks", responses((status = 200, body = HookSecrets)))]
async fn reveal_hook(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    ip: ClientIp,
    Path(hook_id): Path<Uuid>,
) -> AppResult<Json<HookSecrets>> {
    let hook = require_hook_manager(&state, hook_id, auth.user_id).await?;
    audit::record(
        &state,
        AuditEntry::new(AuditAction::HookRevealed, auth.user_id)
            .workspace(hook.workspace_id)
            .resource(hook.id)
            .ip(&ip),
    )
    .await;
    Ok(Json(secrets_response(&state, &hook)))
}

#[utoipa::path(post, path = "/hooks/{hook_id}/rotate", tag = "hooks", responses((status = 200, body = HookSecrets)))]
async fn rotate_hook(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    ip: ClientIp,
    Path(hook_id): Path<Uuid>,
) -> AppResult<Json<HookSecrets>> {
    let hook = require_hook_manager(&state, hook_id, auth.user_id).await?;

    let rotated_key = credential_key(&hook.hook_type).ok_or_else(|| {
        AppError::BadRequest(
            "Only incoming and outgoing webhooks carry a rotatable credential".into(),
        )
    })?;

    let mut config = hook.config.clone();
    let obj = config
        .as_object_mut()
        .ok_or_else(|| AppError::Internal("hook config is not an object".into()))?;
    obj.insert(rotated_key.to_string(), serde_json::json!(generate_token()));

    let updated = state.hook_repo.update_hook_config(hook.id, &config).await?;
    audit::record(
        &state,
        AuditEntry::new(AuditAction::HookRotated, auth.user_id)
            .workspace(hook.workspace_id)
            .resource(hook.id)
            .ip(&ip)
            .details(serde_json::json!({ "credential": rotated_key })),
    )
    .await;
    Ok(Json(secrets_response(&state, &updated)))
}

#[utoipa::path(delete, path = "/hooks/{hook_id}", tag = "hooks", responses((status = 200, body = StatusResponse)))]
async fn delete_hook(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    ip: ClientIp,
    Path(hook_id): Path<Uuid>,
) -> AppResult<Json<StatusResponse>> {
    let hook = require_hook_manager(&state, hook_id, auth.user_id).await?;
    state.hook_repo.delete_hook(hook_id).await?;

    audit::record(
        &state,
        AuditEntry::new(AuditAction::HookDeleted, auth.user_id)
            .workspace(hook.workspace_id)
            .resource(hook.id)
            .ip(&ip)
            .details(serde_json::json!({
                "name": hook.name,
                "hook_type": hook.hook_type,
            })),
    )
    .await;

    Ok(Json(StatusResponse::new("deleted")))
}

#[utoipa::path(post, path = "/hooks/incoming/{token}", tag = "hooks", request_body = IncomingWebhookPayload, responses((status = 200, body = IncomingAccepted)), security(()))]
async fn incoming_webhook(
    State(state): State<Arc<AppState>>,
    Path(token): Path<String>,
    PeerAddr(peer): PeerAddr,
    headers: axum::http::HeaderMap,
    Json(payload): Json<IncomingWebhookPayload>,
) -> AppResult<Json<IncomingAccepted>> {
    let mut conn = state.redis.clone();

    // Bound the source before the database is touched. Keying only on the token
    // means a caller who varies the token gets a fresh bucket every request, and
    // each one still costs a lookup.
    if let Some(ip) = crate::net::client_ip(&headers, peer, &state.config.trusted_proxies) {
        crate::rate_limit::enforce(
            &mut conn,
            &format!("rate_limit:hook_ip:{ip}"),
            120,
            60,
            crate::rate_limit::LimiterFailure::Open,
        )
        .await?;
    }

    crate::rate_limit::enforce(
        &mut conn,
        &format!("rate_limit:hook_incoming:{token}"),
        60,
        60,
        crate::rate_limit::LimiterFailure::Open,
    )
    .await?;

    let hook = state
        .hook_repo
        .find_active_incoming_hook_by_token(&token)
        .await?
        .ok_or_else(|| AppError::Unauthorized("Invalid webhook token".into()))?;

    payload.validate()?;

    let channel_id = bound_channel(&hook.config)
        .ok_or_else(|| AppError::Internal("hook is missing a channel_id".into()))?;

    if let Some(why) = authz::hook_still_acting(
        &state,
        &hook.hook_type,
        hook.workspace_id,
        hook.created_by,
        channel_id,
    )
    .await?
    {
        state.hook_repo.disable(hook.id, why.reason()).await?;
        return Err(AppError::Unauthorized("Invalid webhook token".into()));
    }
    authz::require_not_archived(&authz::find_channel(&state, channel_id).await?)?;

    let composed = crate::blocks::compose(
        &state,
        hook.workspace_id,
        crate::blocks::Input {
            text: payload.text.as_deref(),
            blocks: payload.blocks.as_ref(),
            attachments: payload.attachments.as_ref(),
        },
    )
    .await?;
    if composed.content.trim().is_empty() && composed.layout.is_none() {
        return Err(AppError::Validation(
            "A webhook message needs text, blocks or attachments".into(),
        ));
    }

    let metadata = composed.merged_into(serde_json::json!({ "bot": {
        "hook_id": hook.id,
        "name": payload.username.as_deref().unwrap_or(&hook.name),
        "icon_url": payload.icon_url,
    } }));
    let mut tx = state.pool.begin().await?;
    let (msg, effects) = posting::post_in(
        &state,
        &mut tx,
        Post {
            workspace_id: hook.workspace_id,
            channel_id,
            author_id: hook.created_by,
            content: &composed.content,
            root: None,
            mentioned: &[],
            kind: Kind::App {
                metadata: &metadata,
                followed_by: Followers::AuthorAndAddressed,
            },
        },
    )
    .await?;
    tx.commit().await?;
    effects.dispatch(&state).await;

    let _ = state
        .hook_repo
        .log_execution(
            hook.id,
            "incoming.message",
            &serde_json::json!({ "text": composed.content }),
            Some(200),
            None,
        )
        .await;

    Ok(Json(IncomingAccepted {
        status: "ok",
        message_id: msg.id,
    }))
}

fn redact_secrets(value: Option<&mut serde_json::Value>) {
    if let Some(v) = value {
        redact_value(v);
    }
}

fn redact_value(v: &mut serde_json::Value) {
    match v {
        serde_json::Value::Object(map) => {
            for (key, val) in map.iter_mut() {
                if is_secret_key(key) {
                    *val = serde_json::Value::String("***".to_string());
                } else {
                    redact_value(val);
                }
            }
        }
        serde_json::Value::Array(arr) => {
            for item in arr.iter_mut() {
                redact_value(item);
            }
        }
        _ => {}
    }
}

fn is_secret_key(key: &str) -> bool {
    let lk = key.to_lowercase();
    [
        "secret",
        "token",
        "password",
        "apikey",
        "api_key",
        "credential",
        "bearer",
        "authorization",
    ]
    .iter()
    .any(|needle| lk.contains(needle))
        || lk == "key"
}
