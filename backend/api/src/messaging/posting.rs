use sqlx::PgConnection;
use uuid::Uuid;

use shared_common::errors::{is_unique_violation, AppError, AppResult};

use super::mentions::{addressed_text, expand_mentions, mentions_everyone};
use super::models::{Message, NewMessage, SendMessageRequest};
use super::publisher::Staged;
use super::service::{attach_in, thread_root};
use crate::authz;
use crate::blocks::{self, models::Composed};
use crate::drafts::{self, models::Draft};
use crate::files::{models::FileRecord, service as files};
use crate::gifs::{self, models::Gif};
use crate::middleware::AuthUser;
use crate::state::AppState;
use crate::threads::{self, repo::ReplyFollows};

pub struct Post<'a> {
    pub workspace_id: Uuid,
    pub channel_id: Uuid,
    pub author_id: Uuid,
    pub content: &'a str,
    pub root: Option<&'a Message>,
    pub mentioned: &'a [Uuid],
    pub kind: Kind<'a>,
}

pub enum Kind<'a> {
    Person(Personal<'a>),
    App {
        metadata: &'a serde_json::Value,
        followed_by: Followers,
    },
    System {
        metadata: serde_json::Value,
    },
}

#[derive(Default)]
pub struct Personal<'a> {
    pub also_in_channel: bool,
    pub forwarded_from: Option<Uuid>,
    pub gif: Option<&'a Gif>,
    pub client_message_id: Option<Uuid>,
    pub attachment_ids: &'a [Uuid],
    pub copied: &'a [files::CopiedObject],
    pub layout: Option<&'a Composed>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Followers {
    AuthorAndAddressed,
    AddressedOnly,
}

#[derive(Debug)]
pub enum PostError {
    AlreadyPosted { client_message_id: Uuid },
    Attachments(AppError),
    Failed(AppError),
}

impl From<PostError> for AppError {
    fn from(error: PostError) -> Self {
        match error {
            PostError::AlreadyPosted { .. } => {
                AppError::Conflict("Message id already in use".into())
            }
            PostError::Attachments(e) | PostError::Failed(e) => e,
        }
    }
}

impl From<sqlx::Error> for PostError {
    fn from(error: sqlx::Error) -> Self {
        Self::Failed(error.into())
    }
}

impl From<AppError> for PostError {
    fn from(error: AppError) -> Self {
        Self::Failed(error)
    }
}

#[must_use = "a message nobody is told about has to be staged"]
pub struct Written<'a> {
    pub message: Message,
    workspace_id: Uuid,
    root_id: Option<Uuid>,
    mentioned: &'a [Uuid],
}

#[must_use = "effects are dispatched once the transaction has committed"]
pub struct Effects {
    created: Staged,
    workspace_id: Uuid,
    root_id: Option<Uuid>,
}

impl Written<'_> {
    pub async fn stage_in(
        self,
        state: &AppState,
        conn: &mut PgConnection,
    ) -> AppResult<(Message, Effects)> {
        let created = state
            .publisher
            .stage_message_created(conn, &self.message, self.workspace_id, self.mentioned)
            .await?;
        Ok((
            self.message,
            Effects {
                created,
                workspace_id: self.workspace_id,
                root_id: self.root_id,
            },
        ))
    }
}

impl Effects {
    pub async fn dispatch(self, state: &AppState) {
        state.publisher.dispatch(self.created).await;
        if let Some(root_id) = self.root_id {
            threads::publisher::announce_reply(state, root_id, self.workspace_id).await;
        }
    }
}

pub async fn post_in(
    state: &AppState,
    conn: &mut PgConnection,
    post: Post<'_>,
) -> Result<(Message, Effects), PostError> {
    let written = write_in(state, conn, post).await?;
    Ok(written.stage_in(state, conn).await?)
}

pub async fn write_in<'a>(
    state: &AppState,
    conn: &mut PgConnection,
    post: Post<'a>,
) -> Result<Written<'a>, PostError> {
    let root_id = post.root.map(|root| root.id);
    let (message, followed_by) = match &post.kind {
        Kind::Person(personal) => (
            write_personal_in(state, conn, &post, personal).await?,
            Followers::AuthorAndAddressed,
        ),
        Kind::App {
            metadata,
            followed_by,
        } => (
            state
                .message_repo
                .create_bot_reply_in(
                    conn,
                    post.channel_id,
                    root_id,
                    post.author_id,
                    post.content,
                    metadata,
                    post.mentioned,
                )
                .await?,
            *followed_by,
        ),
        Kind::System { metadata } => (
            state
                .message_repo
                .create_system_message_in(
                    conn,
                    post.channel_id,
                    post.author_id,
                    post.content,
                    metadata.clone(),
                )
                .await?,
            Followers::AddressedOnly,
        ),
    };
    if let Some(root) = post.root {
        let follows = ReplyFollows {
            root_message_id: root.id,
            workspace_id: post.workspace_id,
            replier_id: post.author_id,
            root_author_id: root.user_id,
            mentioned: post.mentioned,
            replied_at: message.created_at,
        };
        match followed_by {
            Followers::AuthorAndAddressed => {
                state.thread_repo.follow_on_reply_in(conn, follows).await?;
            }
            Followers::AddressedOnly => {
                state
                    .thread_repo
                    .follow_on_reply_for_others_in(conn, follows)
                    .await?;
            }
        }
    }
    Ok(Written {
        message,
        workspace_id: post.workspace_id,
        root_id,
        mentioned: post.mentioned,
    })
}

async fn write_personal_in(
    state: &AppState,
    conn: &mut PgConnection,
    post: &Post<'_>,
    personal: &Personal<'_>,
) -> Result<Message, PostError> {
    let message = state
        .message_repo
        .create_message_in(
            conn,
            NewMessage {
                channel_id: post.channel_id,
                user_id: post.author_id,
                content: post.content,
                thread_parent_id: post.root.map(|root| root.id),
                also_in_channel: personal.also_in_channel,
                forwarded_from: personal.forwarded_from,
                gif: personal.gif,
                client_message_id: personal.client_message_id,
                mentioned: post.mentioned,
            },
        )
        .await
        .map_err(|e| match personal.client_message_id {
            Some(client_message_id) if is_unique_violation(&e) => {
                PostError::AlreadyPosted { client_message_id }
            }
            _ => e.into(),
        })?;
    let message = attach_in(
        state,
        conn,
        message,
        personal.attachment_ids,
        personal.copied,
        post.workspace_id,
        post.author_id,
    )
    .await
    .map_err(PostError::Attachments)?;
    match personal.layout {
        Some(composed) => Ok(state
            .message_repo
            .merge_layout_in(conn, message.id, &composed.metadata().into())
            .await?),
        None => Ok(message),
    }
}

pub enum Sent {
    Created(Message),
    AlreadyPresent(Message),
}

impl Sent {
    pub fn into_message(self) -> Message {
        match self {
            Self::Created(message) | Self::AlreadyPresent(message) => message,
        }
    }
}

pub async fn post(
    state: &AppState,
    author: &AuthUser,
    channel_id: Uuid,
    request: SendMessageRequest,
) -> AppResult<Sent> {
    files::check_attachment_ids(&request.attachment_ids)?;
    let input = blocks::Input {
        text: Some(&request.content),
        blocks: request.blocks.as_ref(),
        attachments: request.attachments.as_ref(),
    };
    if input.lays_out() {
        if author.bot.is_none() {
            return Err(AppError::Forbidden(
                "Blocks and attachments are sent by apps".into(),
            ));
        }
        if request.gif.is_some() || request.forwarded_from.is_some() {
            return Err(AppError::Validation(
                "Blocks are sent without a GIF or a forward".into(),
            ));
        }
    }

    let channel =
        authz::require_thread_post_as(state, channel_id, request.thread_parent_id, author)
            .await?
            .channel;
    let composed = blocks::compose(state, channel.workspace_id, input).await?;
    let content = composed.content.as_str();
    let addressed = addressed_text(content, request.forwarded_from.is_some());
    if mentions_everyone(&addressed) {
        authz::require_broadcast(state, &channel, author.user_id).await?;
    }

    let forwarded = match request.forwarded_from {
        Some(source_id) => forwarded_files(state, source_id, author.user_id).await?,
        None => Vec::new(),
    };
    if request.attachment_ids.len() + forwarded.len() > files::MAX_ATTACHMENTS {
        return Err(AppError::Validation(format!(
            "A message can carry at most {} files",
            files::MAX_ATTACHMENTS
        )));
    }
    let gif = match request.gif {
        Some(gif) => {
            if !request.attachment_ids.is_empty() || request.forwarded_from.is_some() {
                return Err(AppError::Validation(
                    "A GIF is sent without files or a forward".into(),
                ));
            }
            let gif = gif.checked()?;
            gifs::service::require_on(state, channel.workspace_id).await?;
            Some(gif)
        }
        None => None,
    };
    if content.trim().is_empty()
        && request.attachment_ids.is_empty()
        && forwarded.is_empty()
        && gif.is_none()
        && composed.layout.is_none()
    {
        return Err(AppError::Validation(
            "Message content cannot be empty".into(),
        ));
    }

    let root = match request.thread_parent_id {
        Some(parent_id) => Some(thread_root(state, channel_id, parent_id).await?),
        None => None,
    };
    let mentioned = expand_mentions(state, channel_id, author.user_id, &addressed).await;
    let copied = files::copy_objects(state, forwarded, channel.workspace_id).await?;

    let post = Post {
        workspace_id: channel.workspace_id,
        channel_id,
        author_id: author.user_id,
        content,
        root: root.as_ref(),
        mentioned: &mentioned,
        kind: Kind::Person(Personal {
            also_in_channel: request.also_to_channel,
            forwarded_from: request.forwarded_from,
            gif: gif.as_ref(),
            client_message_id: request.client_message_id,
            attachment_ids: &request.attachment_ids,
            copied: &copied,
            layout: composed.layout.is_some().then_some(&composed),
        }),
    };
    match send_and_clear_draft(state, post).await {
        Ok((tx, pending)) => {
            tx.commit().await?;
            pending.effects.dispatch(state).await;
            if let Some(draft) = pending.cleared {
                drafts::publisher::announce(state, author.user_id, &draft).await;
            }
            Ok(Sent::Created(pending.message))
        }
        Err(error) => {
            files::discard_copies(state, &copied).await;
            let PostError::AlreadyPosted { client_message_id } = error else {
                return Err(error.into());
            };
            state
                .message_repo
                .find_by_client_id(channel_id, client_message_id)
                .await?
                .map(Sent::AlreadyPresent)
                .ok_or_else(|| error.into())
        }
    }
}

struct Pending {
    message: Message,
    effects: Effects,
    cleared: Option<Draft>,
}

async fn send_and_clear_draft(
    state: &AppState,
    post: Post<'_>,
) -> Result<(sqlx::Transaction<'static, sqlx::Postgres>, Pending), PostError> {
    let (author_id, channel_id) = (post.author_id, post.channel_id);
    let root_id = post.root.map(|root| root.id);
    let mut tx = state.pool.begin().await?;
    let (message, effects) = post_in(state, &mut tx, post).await?;
    let cleared = state
        .draft_repo
        .clear_on_send_in(&mut tx, author_id, channel_id, root_id)
        .await?;
    Ok((
        tx,
        Pending {
            message,
            effects,
            cleared,
        },
    ))
}

async fn forwarded_files(
    state: &AppState,
    source_id: Uuid,
    user_id: Uuid,
) -> AppResult<Vec<FileRecord>> {
    let source = state
        .message_repo
        .find_by_id(source_id)
        .await?
        .filter(|message| message.deleted_at.is_none())
        .ok_or_else(|| AppError::NotFound("The forwarded message is gone".into()))?;
    authz::require_channel_access(state, source.channel_id, user_id).await?;
    Ok(state.file_repo.for_message(source_id).await?)
}
