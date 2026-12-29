use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::Json;
use garde::Validate;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use shared_common::errors::{AppError, AppResult};

use super::mentions::{addressed_text, expand_mentions, mentions_everyone};
use super::models::*;
use super::service::{attach_in, remove_message, thread_root};
use crate::audit::{self, AuditAction, AuditEntry, ClientIp};
use crate::authz;
use crate::blocks::{self, models::Composed, models::Layout};
use crate::bots::{self, models::Scope, Caller};
use crate::drafts;
use crate::files::service as files;
use crate::gifs;
use crate::middleware::AuthUser;
use crate::state::AppState;
use crate::threads::{self, repo::ReplyFollows};
use crate::workspace::models::{ChannelType, WorkspaceRole};

const UNREADS_PER_CHANNEL: i64 = 20;

pub fn router() -> OpenApiRouter<Arc<AppState>> {
    OpenApiRouter::new()
        .routes(routes!(list_messages, send_message))
        .routes(routes!(list_pins))
        .routes(routes!(list_sent))
        .routes(routes!(mark_read))
        .routes(routes!(mark_workspace_read))
        .routes(routes!(mark_unread))
        .routes(routes!(list_unreads))
        .routes(routes!(update_message, delete_message))
        .routes(routes!(hide_unfurls))
        .routes(routes!(refresh_unfurls))
        .routes(routes!(message_history))
        .routes(routes!(pin_message, unpin_message))
        .routes(routes!(list_thread))
        .routes(routes!(locate_message))
        .routes(routes!(list_reactions, add_reaction))
        .routes(routes!(remove_reaction))
        .routes(routes!(search_messages))
}

#[utoipa::path(
    operation_id = "messaging_list_messages",
    get, path = "/channels/{ch_id}/messages", tags = ["messages", "bot"],
    params(ListMessagesQuery),
    security(("bearer" = []), ("bot" = ["channels:history", "groups:history"])),
    responses((status = 200, body = MessagePage)))]
async fn list_messages(
    State(state): State<Arc<AppState>>,
    caller: Caller,
    Path(ch_id): Path<Uuid>,
    Query(params): Query<ListMessagesQuery>,
) -> AppResult<Json<MessagePage>> {
    let access = authz::require_channel_access(&state, ch_id, caller.user_id()).await?;
    let auth = caller.scoped(bots::history_scope(&access.channel))?;
    let limit = params.limit.unwrap_or(50).clamp(1, 200);
    let messages = state
        .message_repo
        .list_channel_messages(ch_id, limit, params.cursor)
        .await?;

    let data = with_reactions(&state, messages).await?;

    let newest = data.first().map(|m| m.message.id);
    let (unread_notifications, marked) = match newest {
        Some(newest) if params.mark_read == Some(true) && params.cursor.is_none() => {
            let marked = read_up_to(&state, &access, auth.user_id, newest).await?;
            let unread = state
                .notification_repo
                .unread_count(auth.user_id, access.channel.workspace_id)
                .await?;
            (Some(unread), marked)
        }
        _ => (None, None),
    };

    Ok(Json(MessagePage {
        data,
        unread_notifications,
        last_read_before: marked.as_ref().and_then(|m| m.before),
        last_read_before_at: marked.and_then(|m| m.before_at),
    }))
}

async fn read_up_to(
    state: &AppState,
    access: &authz::ChannelAccess,
    user_id: Uuid,
    message_id: Uuid,
) -> AppResult<Option<MarkedRead>> {
    let ch_id = access.channel.id;
    let marked = state
        .message_repo
        .mark_read(ch_id, user_id, message_id)
        .await?;
    state
        .notification_repo
        .mark_channel_read(user_id, access.channel.workspace_id, ch_id)
        .await?;
    let read = ReadState {
        channel_id: ch_id,
        unread_count: 0,
        mention_count: 0,
        last_read_message_id: marked.as_ref().and_then(|m| m.boundary),
    };
    if let Err(e) = state
        .publisher
        .publish_read_state(user_id, access.channel.workspace_id, &read)
        .await
    {
        tracing::warn!(channel_id = %ch_id, "failed to announce the read position: {e}");
    }
    Ok(marked)
}

#[utoipa::path(
    operation_id = "messaging_send_message",
    post, path = "/channels/{ch_id}/messages", tags = ["messages", "bot"],
    request_body = SendMessageRequest,
    security(("bearer" = []), ("bot" = ["chat:write"])),
    responses((status = 200, body = Message)))]
async fn send_message(
    State(state): State<Arc<AppState>>,
    caller: Caller,
    Path(ch_id): Path<Uuid>,
    Json(req): Json<SendMessageRequest>,
) -> AppResult<Json<Message>> {
    let auth = caller.scoped(Scope::ChatWrite)?;
    req.validate()?;
    files::check_attachment_ids(&req.attachment_ids)?;
    let input = blocks::Input {
        text: Some(&req.content),
        blocks: req.blocks.as_ref(),
        attachments: req.attachments.as_ref(),
    };
    if input.lays_out() {
        if auth.bot.is_none() {
            return Err(AppError::Forbidden(
                "Blocks and attachments are sent by apps".into(),
            ));
        }
        if req.gif.is_some() || req.forwarded_from.is_some() {
            return Err(AppError::Validation(
                "Blocks are sent without a GIF or a forward".into(),
            ));
        }
    }

    let channel = authz::require_thread_post_as(&state, ch_id, req.thread_parent_id, &auth)
        .await?
        .channel;
    let composed = blocks::compose(&state, channel.workspace_id, input).await?;
    let content = composed.content.as_str();
    let addressed = addressed_text(content, req.forwarded_from.is_some());
    if mentions_everyone(&addressed) {
        authz::require_broadcast(&state, &channel, auth.user_id).await?;
    }

    let forwarded = match req.forwarded_from {
        Some(source_id) => forwarded_files(&state, source_id, auth.user_id).await?,
        None => Vec::new(),
    };
    if req.attachment_ids.len() + forwarded.len() > files::MAX_ATTACHMENTS {
        return Err(AppError::Validation(format!(
            "A message can carry at most {} files",
            files::MAX_ATTACHMENTS
        )));
    }
    let gif = match req.gif {
        Some(gif) => {
            if !req.attachment_ids.is_empty() || req.forwarded_from.is_some() {
                return Err(AppError::Validation(
                    "A GIF is sent without files or a forward".into(),
                ));
            }
            let gif = gif.checked()?;
            gifs::service::require_on(&state, channel.workspace_id).await?;
            Some(gif)
        }
        None => None,
    };
    if content.trim().is_empty()
        && req.attachment_ids.is_empty()
        && forwarded.is_empty()
        && gif.is_none()
        && composed.layout.is_none()
    {
        return Err(AppError::Validation(
            "Message content cannot be empty".into(),
        ));
    }

    let thread_root = match req.thread_parent_id {
        Some(parent_id) => Some(thread_root(&state, ch_id, parent_id).await?),
        None => None,
    };
    let thread_parent_id = thread_root.as_ref().map(|root| root.id);

    // The mention set has to exist before the insert: the unread and mention
    // counters are bumped inside the same transaction that writes the message.
    let mentioned_ids = expand_mentions(&state, ch_id, auth.user_id, &addressed).await;

    let copied = files::copy_objects(&state, forwarded, channel.workspace_id).await?;

    let mut tx = state.pool.begin().await?;
    let created = state
        .message_repo
        .create_message_in(
            &mut tx,
            NewMessage {
                channel_id: ch_id,
                user_id: auth.user_id,
                content,
                thread_parent_id,
                also_in_channel: req.also_to_channel,
                forwarded_from: req.forwarded_from,
                gif: gif.as_ref(),
                client_message_id: req.client_message_id,
                mentioned: &mentioned_ids,
            },
        )
        .await;

    let (msg, staged) = match (created, req.client_message_id) {
        (Ok(msg), _) => {
            let attached = attach_in(
                &state,
                &mut tx,
                msg,
                &req.attachment_ids,
                &copied,
                channel.workspace_id,
                auth.user_id,
            )
            .await;
            let msg = match attached {
                Ok(msg) => msg,
                Err(e) => {
                    drop(tx);
                    files::discard_copies(&state, &copied).await;
                    return Err(e);
                }
            };
            let msg = if composed.layout.is_some() {
                state
                    .message_repo
                    .merge_layout_in(&mut tx, msg.id, &composed.metadata().into())
                    .await?
            } else {
                msg
            };
            if let Some(root) = &thread_root {
                state
                    .thread_repo
                    .follow_on_reply_in(
                        &mut tx,
                        ReplyFollows {
                            root_message_id: root.id,
                            workspace_id: channel.workspace_id,
                            replier_id: auth.user_id,
                            root_author_id: root.user_id,
                            mentioned: &mentioned_ids,
                            replied_at: msg.created_at,
                        },
                    )
                    .await?;
            }
            let cleared = state
                .draft_repo
                .clear_on_send_in(&mut tx, auth.user_id, ch_id, thread_parent_id)
                .await?;
            let staged = state
                .publisher
                .stage_message_created(&mut tx, &msg, channel.workspace_id, &mentioned_ids)
                .await?;
            tx.commit().await?;
            (msg, Some((staged, cleared)))
        }
        // The only unique key a client controls is `(channel_id,
        // client_message_id)`, so a violation means this exact send already
        // landed — in this channel, by definition of the index.
        (Err(ref e), Some(client_id)) if shared_common::errors::is_unique_violation(e) => {
            drop(tx);
            files::discard_copies(&state, &copied).await;
            let existing = state
                .message_repo
                .find_by_client_id(ch_id, client_id)
                .await?
                .ok_or_else(|| AppError::Conflict("Message id already in use".into()))?;
            (existing, None)
        }
        (Err(e), _) => {
            drop(tx);
            files::discard_copies(&state, &copied).await;
            return Err(AppError::Database(e.to_string()));
        }
    };

    if let Some((staged, cleared)) = staged {
        state.publisher.dispatch(staged).await;
        if let Some(root) = &thread_root {
            threads::publisher::announce_reply(&state, root.id, channel.workspace_id).await;
        }
        if let Some(draft) = cleared {
            drafts::publisher::announce(&state, auth.user_id, &draft).await;
        }
    }

    Ok(Json(msg))
}

async fn forwarded_files(
    state: &AppState,
    source_id: Uuid,
    user_id: Uuid,
) -> AppResult<Vec<crate::files::models::FileRecord>> {
    let source = state
        .message_repo
        .find_by_id(source_id)
        .await?
        .filter(|m| m.deleted_at.is_none())
        .ok_or_else(|| AppError::NotFound("The forwarded message is gone".into()))?;
    authz::require_channel_access(state, source.channel_id, user_id).await?;
    Ok(state.file_repo.for_message(source_id).await?)
}

#[utoipa::path(patch, path = "/messages/{msg_id}", tags = ["messages", "bot"],
    request_body = UpdateMessageRequest,
    security(("bearer" = []), ("bot" = ["chat:write"])),
    responses((status = 200, body = Message)))]
async fn update_message(
    State(state): State<Arc<AppState>>,
    caller: Caller,
    Path(msg_id): Path<Uuid>,
    Json(req): Json<UpdateMessageRequest>,
) -> AppResult<Json<Message>> {
    let auth = caller.scoped(Scope::ChatWrite)?;
    req.validate()?;

    let existing = state
        .message_repo
        .find_by_id(msg_id)
        .await?
        .ok_or_else(|| AppError::NotFound("Message not found".into()))?;

    if existing.user_id != auth.user_id {
        return Err(AppError::Forbidden(
            "Can only edit your own messages".into(),
        ));
    }
    if existing.metadata.get("poll").is_some() {
        return Err(AppError::Validation("A poll cannot be edited".into()));
    }
    let input = blocks::Input {
        text: Some(&req.content),
        blocks: req.blocks.as_ref(),
        attachments: req.attachments.as_ref(),
    };
    let laid_out = blocks::has_layout(&existing.metadata);
    if auth.bot.is_none() && (input.lays_out() || laid_out) {
        return Err(AppError::Forbidden(
            "A message built from blocks is edited by the app that sent it".into(),
        ));
    }

    let channel = authz::find_channel(&state, existing.channel_id).await?;
    authz::require_not_archived(&channel)?;
    let composed = if input.lays_out() {
        blocks::compose(&state, channel.workspace_id, input).await?
    } else if laid_out {
        Composed::finish(Some(&req.content), Layout::of(&existing.metadata))
    } else {
        Composed::plain(&req.content)
    };

    let current = files::attachments_in(&existing.metadata);
    let kept: Option<Vec<crate::files::models::Attachment>> =
        req.attachment_ids.as_ref().map(|keep| {
            current
                .iter()
                .filter(|a| keep.contains(&a.id))
                .cloned()
                .collect()
        });
    let remaining = kept.as_ref().map_or(current.len(), Vec::len);
    if composed.content.trim().is_empty()
        && remaining == 0
        && existing.metadata.get("gif").is_none()
        && composed.layout.is_none()
    {
        return Err(AppError::Validation(
            "Message content cannot be empty".into(),
        ));
    }

    let mut tx = state.pool.begin().await?;
    let mut msg = state
        .message_repo
        .update_message_in(&mut tx, msg_id, &composed.content, auth.user_id)
        .await?;
    if laid_out || composed.layout.is_some() {
        msg = state
            .message_repo
            .merge_layout_in(&mut tx, msg_id, &composed.metadata().into())
            .await?;
    }
    let mut removed = Vec::new();
    if let Some(kept) = kept.filter(|kept| kept.len() != current.len()) {
        let keep_ids: Vec<Uuid> = kept.iter().map(|a| a.id).collect();
        removed = state
            .file_repo
            .delete_from_message_except_in(&mut tx, msg_id, &keep_ids)
            .await?;
        let attachments =
            serde_json::to_value(&kept).map_err(|e| AppError::Internal(e.to_string()))?;
        msg = state
            .message_repo
            .set_attachments_in(&mut tx, msg_id, &attachments)
            .await?;
    }
    let staged = state
        .publisher
        .stage_message_updated(&mut tx, &msg, channel.workspace_id)
        .await?;
    tx.commit().await?;

    files::purge_objects(&state, &removed).await;

    state.publisher.dispatch(staged).await;

    Ok(Json(msg))
}

#[utoipa::path(
    post, path = "/messages/{msg_id}/unfurls/refresh", tag = "messages",
    responses((status = 200, body = StatusResponse)))]
async fn refresh_unfurls(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Path(msg_id): Path<Uuid>,
) -> AppResult<Json<StatusResponse>> {
    let existing = state
        .message_repo
        .find_by_id(msg_id)
        .await?
        .ok_or_else(|| AppError::NotFound("Message not found".into()))?;
    if existing.user_id != auth.user_id {
        return Err(AppError::Forbidden(
            "Only the author can refresh a message's previews".into(),
        ));
    }
    let channel = authz::find_channel(&state, existing.channel_id).await?;
    authz::require_not_archived(&channel)?;

    let mut tx = state.pool.begin().await?;
    let msg = state.message_repo.reset_unfurls_in(&mut tx, msg_id).await?;
    let staged = state
        .publisher
        .stage_message_updated(&mut tx, &msg, channel.workspace_id)
        .await?;
    tx.commit().await?;
    state.publisher.dispatch(staged).await;

    Ok(Json(StatusResponse {
        status: "refreshing",
    }))
}

#[utoipa::path(
    delete, path = "/messages/{msg_id}/unfurls", tag = "messages",
    responses((status = 200, body = Message)))]
async fn hide_unfurls(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Path(msg_id): Path<Uuid>,
) -> AppResult<Json<Message>> {
    let existing = state
        .message_repo
        .find_by_id(msg_id)
        .await?
        .ok_or_else(|| AppError::NotFound("Message not found".into()))?;
    if existing.user_id != auth.user_id {
        return Err(AppError::Forbidden(
            "Only the author can remove a message's previews".into(),
        ));
    }
    let channel = authz::find_channel(&state, existing.channel_id).await?;
    authz::require_not_archived(&channel)?;

    let mut tx = state.pool.begin().await?;
    let msg = state.message_repo.hide_unfurls_in(&mut tx, msg_id).await?;
    let staged = state
        .publisher
        .stage_message_updated(&mut tx, &msg, channel.workspace_id)
        .await?;
    tx.commit().await?;
    state.publisher.dispatch(staged).await;

    Ok(Json(msg))
}

/// The author sees their own prior versions; a workspace admin sees anyone's,
/// and that read is audited. Everyone else gets the "edited" marker and nothing
/// behind it — showing every earlier draft to every reader is a different
/// product from the one people think they are using.
#[utoipa::path(
    operation_id = "messaging_message_history",
    get, path = "/messages/{msg_id}/history", tag = "messages",
    responses((status = 200, body = DataList<MessageEdit>)))]
async fn message_history(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    ip: ClientIp,
    Path(msg_id): Path<Uuid>,
) -> AppResult<Json<DataList<MessageEdit>>> {
    let message = state
        .message_repo
        .find_by_id(msg_id)
        .await?
        .ok_or_else(|| AppError::NotFound("Message not found".into()))?;
    let access = authz::require_channel_access(&state, message.channel_id, auth.user_id).await?;

    if message.user_id != auth.user_id {
        authz::require_workspace_role(
            &state,
            access.channel.workspace_id,
            auth.user_id,
            &WorkspaceRole::Admin,
        )
        .await?;
        audit::record(
            &state,
            AuditEntry::new(AuditAction::MessageHistoryRead, auth.user_id)
                .workspace(access.channel.workspace_id)
                .resource(msg_id)
                .ip(&ip)
                .details(serde_json::json!({ "author_id": message.user_id })),
        )
        .await;
    }

    let edits = state.message_repo.list_edits(msg_id).await?;
    Ok(Json(edits.into()))
}

#[utoipa::path(
    operation_id = "messaging_delete_message",
    delete, path = "/messages/{msg_id}", tags = ["messages", "bot"],
    security(("bearer" = []), ("bot" = ["chat:write"])),
    responses((status = 200, body = StatusResponse)))]
async fn delete_message(
    State(state): State<Arc<AppState>>,
    caller: Caller,
    ip: ClientIp,
    Path(msg_id): Path<Uuid>,
) -> AppResult<Json<StatusResponse>> {
    let auth = caller.scoped(Scope::ChatWrite)?;
    let existing = state
        .message_repo
        .find_by_id(msg_id)
        .await?
        .ok_or_else(|| AppError::NotFound("Message not found".into()))?;

    if existing.user_id != auth.user_id {
        let can_mod = state
            .message_repo
            .can_moderate_channel(existing.channel_id, auth.user_id)
            .await?;
        if !can_mod {
            return Err(AppError::Forbidden(
                "Can only delete your own messages".into(),
            ));
        }
    }

    let channel = authz::find_channel(&state, existing.channel_id).await?;
    authz::require_not_archived(&channel)?;
    remove_message(&state, &existing, channel.workspace_id).await?;

    audit::record(
        &state,
        AuditEntry::new(AuditAction::MessageDeleted, auth.user_id)
            .workspace(channel.workspace_id)
            .resource(msg_id)
            .ip(&ip)
            .details(serde_json::json!({
                "channel_id": existing.channel_id,
                "author_id": existing.user_id,
                "moderated": existing.user_id != auth.user_id,
            })),
    )
    .await;

    Ok(Json(StatusResponse { status: "deleted" }))
}

#[utoipa::path(post, path = "/messages/{msg_id}/pin", tag = "messages",
    responses((status = 200, body = StatusResponse)))]
async fn pin_message(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Path(msg_id): Path<Uuid>,
) -> AppResult<Json<StatusResponse>> {
    let existing = state
        .message_repo
        .find_by_id(msg_id)
        .await?
        .ok_or_else(|| AppError::NotFound("Message not found".into()))?;

    let can_mod = state
        .message_repo
        .can_moderate_channel(existing.channel_id, auth.user_id)
        .await?;
    if !can_mod {
        return Err(AppError::Forbidden(
            "Requires channel or workspace admin".into(),
        ));
    }

    let channel = authz::find_channel(&state, existing.channel_id).await?;
    authz::require_not_archived(&channel)?;
    let mut tx = state.pool.begin().await?;
    let msg = state
        .message_repo
        .set_pinned_in(&mut tx, msg_id, true)
        .await?;
    let staged = state
        .publisher
        .stage_message_pinned(&mut tx, msg_id, msg.channel_id, channel.workspace_id, true)
        .await?;
    tx.commit().await?;
    state.publisher.dispatch(staged).await;

    Ok(Json(StatusResponse { status: "pinned" }))
}

#[utoipa::path(delete, path = "/messages/{msg_id}/pin", tag = "messages",
    responses((status = 200, body = StatusResponse)))]
async fn unpin_message(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Path(msg_id): Path<Uuid>,
) -> AppResult<Json<StatusResponse>> {
    let existing = state
        .message_repo
        .find_by_id(msg_id)
        .await?
        .ok_or_else(|| AppError::NotFound("Message not found".into()))?;

    let can_mod = state
        .message_repo
        .can_moderate_channel(existing.channel_id, auth.user_id)
        .await?;
    if !can_mod {
        return Err(AppError::Forbidden(
            "Requires channel or workspace admin".into(),
        ));
    }

    let channel = authz::find_channel(&state, existing.channel_id).await?;
    authz::require_not_archived(&channel)?;
    let mut tx = state.pool.begin().await?;
    let msg = state
        .message_repo
        .set_pinned_in(&mut tx, msg_id, false)
        .await?;
    let staged = state
        .publisher
        .stage_message_pinned(&mut tx, msg_id, msg.channel_id, channel.workspace_id, false)
        .await?;
    tx.commit().await?;
    state.publisher.dispatch(staged).await;

    Ok(Json(StatusResponse { status: "unpinned" }))
}

#[utoipa::path(get, path = "/channels/{ch_id}/pins", tag = "messages",
    responses((status = 200, body = DataList<Message>)))]
async fn list_pins(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Path(ch_id): Path<Uuid>,
) -> AppResult<Json<DataList<Message>>> {
    authz::require_channel_access(&state, ch_id, auth.user_id).await?;
    let pins = state.message_repo.list_pinned(ch_id).await?;
    Ok(Json(pins.into()))
}

#[utoipa::path(get, path = "/workspaces/{ws_id}/sent-messages", tag = "drafts",
    params(SentQuery),
    responses((status = 200, body = DataList<Message>)))]
async fn list_sent(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Path(ws_id): Path<Uuid>,
    Query(query): Query<SentQuery>,
) -> AppResult<Json<DataList<Message>>> {
    authz::require_workspace_member(&state, ws_id, auth.user_id).await?;
    let limit = query.limit.unwrap_or(30).clamp(1, 100);
    let sent = state
        .message_repo
        .list_sent(auth.user_id, ws_id, limit, query.cursor)
        .await?;
    Ok(Json(sent.into()))
}

async fn with_reactions(
    state: &AppState,
    messages: Vec<Message>,
) -> AppResult<Vec<MessageWithReactions>> {
    let message_ids: Vec<Uuid> = messages.iter().map(|m| m.id).collect();
    let reactions = state
        .message_repo
        .list_reactions_for_messages(&message_ids)
        .await?;

    let mut reactions_map: HashMap<Uuid, Vec<Reaction>> = HashMap::new();
    for reaction in reactions {
        reactions_map
            .entry(reaction.message_id)
            .or_default()
            .push(reaction);
    }

    Ok(messages
        .into_iter()
        .map(|message| {
            let reactions = reactions_map.remove(&message.id).unwrap_or_default();
            MessageWithReactions { message, reactions }
        })
        .collect())
}

#[utoipa::path(
    operation_id = "messaging_list_thread",
    get, path = "/messages/{msg_id}/thread", tags = ["messages", "bot"],
    params(ThreadQuery),
    security(("bearer" = []), ("bot" = ["channels:history", "groups:history"])),
    responses((status = 200, body = DataList<MessageWithReactions>)))]
async fn list_thread(
    State(state): State<Arc<AppState>>,
    caller: Caller,
    Path(msg_id): Path<Uuid>,
    Query(params): Query<ThreadQuery>,
) -> AppResult<Json<DataList<MessageWithReactions>>> {
    let channel_id = state
        .message_repo
        .find_root(msg_id)
        .await?
        .ok_or_else(|| AppError::NotFound("Message not found".into()))?
        .channel_id;
    let access =
        authz::require_message_access(&state, channel_id, msg_id, caller.user_id()).await?;
    caller.scoped(bots::history_scope(&access.channel))?;
    let limit = params.limit.unwrap_or(50).clamp(1, 200);
    let messages = state
        .message_repo
        .list_thread_messages(msg_id, limit, params.cursor)
        .await?;
    Ok(Json(with_reactions(&state, messages).await?.into()))
}

#[utoipa::path(get, path = "/messages/{msg_id}/location", tag = "messages",
    responses((status = 200, body = MessageLocation)))]
async fn locate_message(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Path(msg_id): Path<Uuid>,
) -> AppResult<Json<MessageLocation>> {
    let not_found = || AppError::NotFound("Message not found".into());
    let message = state
        .message_repo
        .find_root(msg_id)
        .await?
        .ok_or_else(not_found)?;
    let access = match authz::require_channel_access(&state, message.channel_id, auth.user_id).await
    {
        Ok(access) => access,
        Err(AppError::Forbidden(_)) => return Err(not_found()),
        Err(e) => return Err(e),
    };
    let kind = match access.channel.channel_type {
        ChannelType::Dm => LocationKind::Dm,
        ChannelType::GroupDm => LocationKind::GroupDm,
        ChannelType::Public | ChannelType::Private => LocationKind::Channel,
    };
    Ok(Json(MessageLocation {
        workspace_id: access.channel.workspace_id,
        channel_id: message.channel_id,
        kind,
        thread_parent_id: message.thread_parent_id,
        joined: access.channel_member.is_some(),
    }))
}

#[utoipa::path(get, path = "/messages/{msg_id}/reactions", tag = "messages",
    responses((status = 200, body = DataList<Reaction>)))]
async fn list_reactions(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Path(msg_id): Path<Uuid>,
) -> AppResult<Json<DataList<Reaction>>> {
    let channel_id = state
        .message_repo
        .find_by_id(msg_id)
        .await?
        .ok_or_else(|| AppError::NotFound("Message not found".into()))?
        .channel_id;
    authz::require_message_access(&state, channel_id, msg_id, auth.user_id).await?;
    let reactions = state.message_repo.list_reactions(msg_id).await?;
    Ok(Json(reactions.into()))
}

#[utoipa::path(
    operation_id = "messaging_add_reaction",
    post, path = "/messages/{msg_id}/reactions", tags = ["messages", "bot"],
    request_body = AddReactionRequest,
    security(("bearer" = []), ("bot" = ["reactions:write"])),
    responses((status = 200, body = Reaction)))]
async fn add_reaction(
    State(state): State<Arc<AppState>>,
    caller: Caller,
    Path(msg_id): Path<Uuid>,
    Json(req): Json<AddReactionRequest>,
) -> AppResult<Json<Reaction>> {
    let auth = caller.scoped(Scope::ReactionsWrite)?;
    req.validate()?;
    let msg = state
        .message_repo
        .find_by_id(msg_id)
        .await?
        .ok_or_else(|| AppError::NotFound("Message not found".into()))?;

    let access =
        authz::require_message_access(&state, msg.channel_id, msg.id, auth.user_id).await?;
    authz::require_not_archived(&access.channel)?;
    if let Some(name) = shared_common::validation::custom_emoji_name(&req.emoji) {
        state
            .emoji_repo
            .find_by_name(access.channel.workspace_id, name)
            .await?
            .ok_or_else(|| {
                AppError::Validation(format!(":{name}: is not an emoji in this workspace"))
            })?;
    }

    let mut tx = state.pool.begin().await?;
    let reaction = state
        .message_repo
        .add_reaction_in(&mut tx, msg_id, auth.user_id, &req.emoji)
        .await
        .map_err(|e| {
            if shared_common::errors::is_unique_violation(&e) {
                AppError::Conflict("You already reacted with this emoji".into())
            } else {
                AppError::Database(e.to_string())
            }
        })?;
    let staged = state
        .publisher
        .stage_reaction_added(&mut tx, &reaction, &msg, access.channel.workspace_id)
        .await?;
    tx.commit().await?;
    state.publisher.dispatch(staged).await;

    Ok(Json(reaction))
}

#[utoipa::path(
    operation_id = "messaging_remove_reaction",
    delete, path = "/messages/{msg_id}/reactions/{emoji}", tags = ["messages", "bot"],
    security(("bearer" = []), ("bot" = ["reactions:write"])),
    responses((status = 200, body = StatusResponse)))]
async fn remove_reaction(
    State(state): State<Arc<AppState>>,
    caller: Caller,
    Path((msg_id, emoji)): Path<(Uuid, String)>,
) -> AppResult<Json<StatusResponse>> {
    let auth = caller.scoped(Scope::ReactionsWrite)?;
    let msg = state
        .message_repo
        .find_by_id(msg_id)
        .await?
        .ok_or_else(|| AppError::NotFound("Message not found".into()))?;

    let access =
        authz::require_message_access(&state, msg.channel_id, msg.id, auth.user_id).await?;
    authz::require_not_archived(&access.channel)?;

    let mut tx = state.pool.begin().await?;
    state
        .message_repo
        .remove_reaction_in(&mut tx, msg_id, auth.user_id, &emoji)
        .await?;
    let staged = state
        .publisher
        .stage_reaction_removed(
            &mut tx,
            &msg,
            access.channel.workspace_id,
            auth.user_id,
            &emoji,
        )
        .await?;
    tx.commit().await?;
    state.publisher.dispatch(staged).await;

    Ok(Json(StatusResponse { status: "removed" }))
}

#[utoipa::path(
    operation_id = "messaging_mark_read",
    post, path = "/channels/{ch_id}/read", tag = "messages",
    request_body = MarkReadRequest,
    responses((status = 200, body = StatusResponse)))]
async fn mark_read(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Path(ch_id): Path<Uuid>,
    Json(req): Json<MarkReadRequest>,
) -> AppResult<Json<StatusResponse>> {
    let access = authz::require_channel_access(&state, ch_id, auth.user_id).await?;
    read_up_to(&state, &access, auth.user_id, req.message_id).await?;
    Ok(Json(StatusResponse { status: "read" }))
}

#[utoipa::path(
    post, path = "/workspaces/{ws_id}/read", tag = "messages",
    responses((status = 200, body = StatusResponse)))]
async fn mark_workspace_read(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Path(ws_id): Path<Uuid>,
) -> AppResult<Json<StatusResponse>> {
    authz::require_workspace_member(&state, ws_id, auth.user_id).await?;
    let changed = state
        .message_repo
        .mark_workspace_read(ws_id, auth.user_id)
        .await?;
    state
        .notification_repo
        .mark_channels_read(auth.user_id, ws_id)
        .await?;
    for read in &changed {
        if let Err(e) = state
            .publisher
            .publish_read_state(auth.user_id, ws_id, read)
            .await
        {
            tracing::warn!(channel_id = %read.channel_id, "failed to announce the read position: {e}");
        }
    }
    Ok(Json(StatusResponse { status: "read" }))
}

#[utoipa::path(
    get, path = "/workspaces/{ws_id}/unreads", tag = "messages",
    params(UnreadsQuery),
    responses((status = 200, body = UnreadsPage)))]
async fn list_unreads(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Path(ws_id): Path<Uuid>,
    Query(params): Query<UnreadsQuery>,
) -> AppResult<Json<UnreadsPage>> {
    authz::require_workspace_member(&state, ws_id, auth.user_id).await?;
    let limit = params.limit.unwrap_or(20).clamp(1, 50);
    let offset = params.offset.unwrap_or(0).max(0);

    let mut channels = state
        .message_repo
        .list_unread_channels(ws_id, auth.user_id, limit + 1, offset)
        .await?;
    let next_offset = (channels.len() as i64 > limit).then_some(offset + limit);
    channels.truncate(limit as usize);

    let ids: Vec<Uuid> = channels.iter().map(|c| c.channel_id).collect();
    let mut by_channel: HashMap<Uuid, Vec<Message>> = HashMap::new();
    for message in state
        .message_repo
        .newest_unread_messages(&ids, auth.user_id, UNREADS_PER_CHANNEL)
        .await?
    {
        by_channel
            .entry(message.channel_id)
            .or_default()
            .push(message);
    }

    let data = channels
        .into_iter()
        .map(|c| UnreadGroup {
            messages: by_channel.remove(&c.channel_id).unwrap_or_default(),
            channel_id: c.channel_id,
            channel_name: c.channel_name,
            channel_type: c.channel_type,
            muted: c.muted,
            unread_count: c.unread_count,
            mention_count: c.mention_count,
            last_activity_at: c.last_activity_at,
        })
        .collect();

    Ok(Json(UnreadsPage { data, next_offset }))
}

#[utoipa::path(
    post, path = "/channels/{ch_id}/unread", tag = "messages",
    request_body = MarkReadRequest,
    responses((status = 200, body = ReadState)))]
async fn mark_unread(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Path(ch_id): Path<Uuid>,
    Json(req): Json<MarkReadRequest>,
) -> AppResult<Json<ReadState>> {
    let access = authz::require_channel_access(&state, ch_id, auth.user_id).await?;
    let read = state
        .message_repo
        .mark_unread(ch_id, auth.user_id, req.message_id)
        .await?
        .ok_or_else(|| AppError::NotFound("Message not found in this channel".into()))?;
    if let Err(e) = state
        .publisher
        .publish_read_state(auth.user_id, access.channel.workspace_id, &read)
        .await
    {
        tracing::warn!(channel_id = %ch_id, "failed to announce the read position: {e}");
    }
    Ok(Json(read))
}

#[utoipa::path(get, path = "/search", tag = "messages",
    params(SearchQuery),
    responses((status = 200, body = SearchResponse)))]
async fn search_messages(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Query(params): Query<SearchQuery>,
) -> AppResult<Json<SearchResponse>> {
    let query = params.q.as_deref().unwrap_or_default().trim().to_string();
    if query.is_empty() && !params.has_filter() {
        return Err(AppError::Validation(
            "Search needs words or at least one filter".into(),
        ));
    }

    let member = authz::require_workspace_member(&state, params.workspace_id, auth.user_id).await?;

    if let Some(ch_id) = params.channel_id {
        authz::require_channel_access(&state, ch_id, auth.user_id).await?;
    }

    let limit = params.limit.unwrap_or(20).clamp(1, 100);
    let offset = params.offset.unwrap_or(0).max(0);

    let scope = match params.channel_id {
        Some(_) => SearchScope::All,
        None => params.scope.unwrap_or(SearchScope::All),
    };

    let messages = state
        .message_repo
        .search(crate::messaging::repo::MessageSearch {
            query: &query,
            workspace_id: params.workspace_id,
            requester_id: auth.user_id,
            requester_is_guest: member.role == WorkspaceRole::Guest,
            channel_id: params.channel_id,
            author_id: params.user_id,
            has: params.has,
            after: params.after,
            before: params.before,
            scope,
            limit,
            offset,
        })
        .await?;
    let ids: Vec<Uuid> = messages.iter().map(|m| m.channel_id).collect();
    let names = state.workspace_service.repo.channel_names(&ids).await?;
    let data = messages
        .into_iter()
        .map(|message| SearchHit {
            channel_name: names.get(&message.channel_id).cloned(),
            message,
        })
        .collect();

    Ok(Json(SearchResponse { data }))
}
