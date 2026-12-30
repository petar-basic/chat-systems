use std::sync::Arc;

use axum::extract::{Path, State};
use axum::Json;
use base64::Engine;
use hmac::{Hmac, KeyInit, Mac};
use redis::AsyncCommands;
use sha1::Sha1;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use shared_common::errors::{AppError, AppResult};

use super::models::{
    ActiveHuddle, HuddleStarted, HuddleThread, IceServer, IceServersResponse, InviteRequest,
    NewSession, SfuToken, StartHuddleRequest,
};
use super::repo::HuddleRepo;
use super::{service, sfu};
use crate::authz;
use crate::conversations::service::{open_direct, require_reachable};
use crate::dto::{DataList, StatusResponse};
use crate::messaging::posting::{self, Kind, Post};
use crate::middleware::AuthUser;
use crate::state::AppState;

type HmacSha1 = Hmac<Sha1>;

pub fn router() -> OpenApiRouter<Arc<AppState>> {
    OpenApiRouter::new()
        .routes(routes!(ice_servers))
        .routes(routes!(active_huddles))
        .routes(routes!(start_huddle))
        .routes(routes!(invite_to_huddle))
        .routes(routes!(cancel_huddle))
        .routes(routes!(sfu_token))
        .routes(routes!(huddle_thread))
}

#[utoipa::path(get, path = "/workspaces/{ws_id}/active-huddles", tag = "huddles", responses((status = 200, body = DataList<ActiveHuddle>)))]
async fn active_huddles(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Path(ws_id): Path<Uuid>,
) -> AppResult<Json<DataList<ActiveHuddle>>> {
    authz::require_workspace_member(&state, ws_id, auth.user_id).await?;

    let sessions = state
        .huddle_repo
        .list_open_channel_sessions(ws_id, auth.user_id)
        .await?;

    let mut conn = state.redis.clone();
    let mut active = Vec::new();
    for session in sessions {
        let key = format!("huddle:{}:members", session.id);
        let count: i64 = conn.scard(&key).await.unwrap_or(0);
        if count > 0 {
            active.push(ActiveHuddle {
                huddle_id: session.id,
                channel_id: session.channel_id,
                initiator_id: session.initiated_by,
            });
        }
    }

    Ok(Json(DataList { data: active }))
}

fn require_calls(state: &AppState) -> AppResult<()> {
    if !state.config.sfu_enabled() {
        return Err(AppError::NotFound("Calls are off on this server".into()));
    }
    Ok(())
}

async fn ring(state: &AppState, ws_id: Uuid, huddle_id: Uuid, from: Uuid, to: Uuid) {
    let quiet = state
        .notification_repo
        .is_dnd_active(ws_id, to)
        .await
        .unwrap_or(false);
    let _ = state
        .publisher
        .publish_scoped(
            "huddle.ring",
            ws_id,
            serde_json::json!({
                "huddle_id": huddle_id,
                "workspace_id": ws_id,
                "from_user_id": from,
                "to_user_id": to,
                "quiet": quiet,
            }),
        )
        .await;
}

#[utoipa::path(post, path = "/workspaces/{ws_id}/huddles/{huddle_id}/invite", tag = "huddles", request_body = InviteRequest, responses((status = 200, body = StatusResponse)))]
async fn invite_to_huddle(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Path((ws_id, huddle_id)): Path<(Uuid, Uuid)>,
    Json(req): Json<InviteRequest>,
) -> AppResult<Json<StatusResponse>> {
    let inviter = authz::require_workspace_member(&state, ws_id, auth.user_id).await?;
    require_calls(&state)?;
    state
        .huddle_repo
        .find_open(ws_id, huddle_id)
        .await?
        .ok_or_else(|| AppError::NotFound("Huddle not found".into()))?;
    let mut conn = state.redis.clone();
    let inviter_in_huddle: bool = conn
        .sismember(
            format!("huddle:{huddle_id}:members"),
            auth.user_id.to_string(),
        )
        .await
        .unwrap_or(false);
    if !inviter_in_huddle {
        return Err(AppError::Forbidden(
            "Only someone in the huddle can invite to it".into(),
        ));
    }

    for invitee in req.user_ids {
        if invitee == auth.user_id {
            continue;
        }
        if require_reachable(&state, &inviter, invitee).await.is_err() {
            continue;
        }
        state
            .huddle_repo
            .invite(huddle_id, invitee, auth.user_id)
            .await?;
        ring(&state, ws_id, huddle_id, auth.user_id, invitee).await;
    }

    Ok(Json(StatusResponse::new("ok")))
}

#[utoipa::path(post, path = "/workspaces/{ws_id}/huddles/{huddle_id}/cancel", tag = "huddles", responses((status = 200, body = StatusResponse)))]
async fn cancel_huddle(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Path((ws_id, huddle_id)): Path<(Uuid, Uuid)>,
) -> AppResult<Json<StatusResponse>> {
    authz::require_workspace_member(&state, ws_id, auth.user_id).await?;
    let session = state
        .huddle_repo
        .find(huddle_id)
        .await?
        .filter(|session| session.workspace_id == ws_id)
        .ok_or_else(|| AppError::NotFound("Huddle not found".into()))?;
    if session.initiated_by != auth.user_id {
        return Err(AppError::Forbidden(
            "Only the person who started a huddle can cancel it".into(),
        ));
    }

    if session.ended_at.is_none() {
        service::end_if_empty(&state, huddle_id).await?;
    }
    let open = state
        .huddle_repo
        .find_open(ws_id, huddle_id)
        .await?
        .is_some();
    Ok(Json(StatusResponse::new(if open {
        "active"
    } else {
        "ended"
    })))
}

#[utoipa::path(post, path = "/workspaces/{ws_id}/huddles", tag = "huddles", request_body = StartHuddleRequest, responses((status = 200, body = HuddleStarted)))]
async fn start_huddle(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Path(ws_id): Path<Uuid>,
    Json(req): Json<StartHuddleRequest>,
) -> AppResult<Json<HuddleStarted>> {
    let starter = authz::require_workspace_member(&state, ws_id, auth.user_id).await?;
    require_calls(&state)?;

    let (posted_in, channel_id, dm_partner_id) = match (req.channel_id, req.dm_partner_id) {
        (Some(channel_id), None) => {
            let channel = authz::require_channel_access(&state, channel_id, auth.user_id)
                .await?
                .channel;
            authz::require_not_archived(&channel)?;
            if channel.workspace_id != ws_id {
                return Err(AppError::BadRequest(
                    "Channel does not belong to workspace".into(),
                ));
            }
            (channel_id, Some(channel_id), None)
        }
        (None, Some(partner_id)) => {
            require_reachable(&state, &starter, partner_id).await?;
            let direct = open_direct(&state, ws_id, auth.user_id, partner_id).await?;
            (direct.id, None, Some(partner_id))
        }
        _ => {
            return Err(AppError::BadRequest(
                "Provide exactly one of channel_id or dm_partner_id".into(),
            ))
        }
    };

    let huddle_id = Uuid::new_v4();
    let mut tx = state.pool.begin().await?;
    let (msg, effects) = posting::post_in(
        &state,
        &mut tx,
        Post {
            workspace_id: ws_id,
            channel_id: posted_in,
            author_id: auth.user_id,
            content: "started a huddle",
            root: None,
            mentioned: &[],
            kind: Kind::System {
                metadata: serde_json::json!({ "kind": "huddle_started", "huddle_id": huddle_id, "initiator_id": auth.user_id }),
            },
        },
    )
    .await?;
    HuddleRepo::start_session_in(
        &mut tx,
        NewSession {
            id: huddle_id,
            workspace_id: ws_id,
            channel_id,
            dm_partner_id,
            initiated_by: auth.user_id,
            message_id: msg.id,
        },
    )
    .await?;
    tx.commit().await?;
    effects.dispatch(&state).await;

    if let Some(channel_id) = channel_id {
        let _ = state
            .publisher
            .publish(
                "huddle.started",
                serde_json::json!({
                    "huddle_id": huddle_id,
                    "workspace_id": ws_id,
                    "channel_id": channel_id,
                    "initiator_id": auth.user_id,
                }),
            )
            .await;
    }
    if let Some(partner_id) = dm_partner_id {
        ring(&state, ws_id, huddle_id, auth.user_id, partner_id).await;
    }

    Ok(Json(HuddleStarted {
        huddle_id,
        message_id: msg.id,
    }))
}

#[utoipa::path(get, path = "/huddles/{huddle_id}/thread", tag = "huddles", responses((status = 200, body = HuddleThread)))]
async fn huddle_thread(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Path(huddle_id): Path<Uuid>,
) -> AppResult<Json<HuddleThread>> {
    let not_found = || AppError::NotFound("This huddle has no thread".into());
    let message_id = state
        .huddle_repo
        .find(huddle_id)
        .await?
        .and_then(|session| session.message_id)
        .ok_or_else(not_found)?;
    let message = state
        .message_repo
        .find_by_id(message_id)
        .await?
        .ok_or_else(not_found)?;
    let in_channel = authz::require_channel_access(&state, message.channel_id, auth.user_id)
        .await
        .is_ok();
    if !in_channel {
        authz::require_message_access(&state, message.channel_id, message.id, auth.user_id).await?;
    }
    Ok(Json(HuddleThread {
        message,
        in_channel,
    }))
}

#[utoipa::path(post, path = "/huddles/{huddle_id}/sfu-token", tag = "huddles", responses((status = 200, body = SfuToken)))]
async fn sfu_token(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Path(huddle_id): Path<Uuid>,
) -> AppResult<Json<SfuToken>> {
    require_calls(&state)?;
    if !shared_common::huddle_access::may_join_huddle(&state.pool, huddle_id, auth.user_id).await? {
        return Err(AppError::Forbidden("You can't join this huddle".into()));
    }
    let room = state
        .huddle_repo
        .ensure_livekit_room(huddle_id, &sfu::room_for(huddle_id))
        .await?;
    let (token, expires_at) =
        sfu::access_token(&state.config, &room, auth.user_id, chrono::Utc::now())?;
    Ok(Json(SfuToken {
        url: state.config.livekit_url.clone(),
        room,
        token,
        expires_at,
    }))
}

#[utoipa::path(get, path = "/workspaces/{ws_id}/ice-servers", tag = "huddles", responses((status = 200, body = IceServersResponse)))]
async fn ice_servers(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Path(ws_id): Path<Uuid>,
) -> AppResult<Json<IceServersResponse>> {
    authz::require_workspace_member(&state, ws_id, auth.user_id).await?;

    let cfg = &state.config;
    let mut servers = Vec::new();

    let stun_urls = split_urls(&cfg.stun_urls);
    if !stun_urls.is_empty() {
        servers.push(IceServer {
            urls: stun_urls,
            username: None,
            credential: None,
        });
    }

    let turn_urls = split_urls(&cfg.turn_urls);
    if !turn_urls.is_empty() && !cfg.turn_secret.is_empty() {
        let expiry = chrono::Utc::now().timestamp() + cfg.turn_ttl_secs;
        let username = format!("{}:{}", expiry, auth.user_id);
        let credential = turn_credential(&cfg.turn_secret, &username)?;
        servers.push(IceServer {
            urls: turn_urls,
            username: Some(username),
            credential: Some(credential),
        });
    }

    Ok(Json(IceServersResponse {
        ice_servers: servers,
        ttl: cfg.turn_ttl_secs,
    }))
}

fn split_urls(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

fn turn_credential(secret: &str, username: &str) -> AppResult<String> {
    let mut mac = HmacSha1::new_from_slice(secret.as_bytes())
        .map_err(|e| AppError::Internal(format!("TURN HMAC init failed: {e}")))?;
    mac.update(username.as_bytes());
    let digest = mac.finalize().into_bytes();
    Ok(base64::engine::general_purpose::STANDARD.encode(digest))
}
