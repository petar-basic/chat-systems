use std::collections::HashMap;

use sqlx::PgConnection;
use uuid::Uuid;

use shared_common::errors::{AppError, AppResult};

use super::models::*;
use super::service::WorkspaceService;

impl WorkspaceService {
    pub async fn find_workspace(&self, workspace_id: Uuid) -> sqlx::Result<Option<Workspace>> {
        self.repo.find_workspace_by_id(workspace_id).await
    }

    pub async fn require_workspace(&self, workspace_id: Uuid) -> AppResult<Workspace> {
        self.find_workspace(workspace_id)
            .await?
            .ok_or_else(|| AppError::NotFound("Workspace not found".into()))
    }

    pub async fn workspaces_of(&self, user_id: Uuid) -> sqlx::Result<Vec<Workspace>> {
        self.repo.list_user_workspaces(user_id).await
    }

    pub async fn find_member(
        &self,
        workspace_id: Uuid,
        user_id: Uuid,
    ) -> sqlx::Result<Option<WorkspaceMember>> {
        self.repo.get_member(workspace_id, user_id).await
    }

    pub async fn member_name(
        &self,
        workspace_id: Uuid,
        user_id: Uuid,
    ) -> sqlx::Result<Option<String>> {
        self.repo.inviter_name(workspace_id, user_id).await
    }

    pub async fn share_a_channel(&self, a: Uuid, b: Uuid) -> sqlx::Result<bool> {
        self.repo.share_a_channel(a, b).await
    }

    pub async fn find_channel(&self, channel_id: Uuid) -> sqlx::Result<Option<Channel>> {
        self.repo.find_channel_by_id(channel_id).await
    }

    pub async fn find_channel_in(
        &self,
        workspace_id: Uuid,
        channel_id: Uuid,
    ) -> sqlx::Result<Option<Channel>> {
        Ok(self
            .find_channel(channel_id)
            .await?
            .filter(|channel| channel.workspace_id == workspace_id))
    }

    pub async fn find_channel_member(
        &self,
        channel_id: Uuid,
        user_id: Uuid,
    ) -> sqlx::Result<Option<ChannelMember>> {
        self.repo.get_channel_member(channel_id, user_id).await
    }

    pub async fn channel_names(&self, ids: &[Uuid]) -> sqlx::Result<HashMap<Uuid, String>> {
        self.repo.channel_names(ids).await
    }

    pub async fn remove_member_in(
        &self,
        conn: &mut PgConnection,
        workspace_id: Uuid,
        user_id: Uuid,
    ) -> sqlx::Result<Vec<Uuid>> {
        self.repo
            .remove_member_in(conn, workspace_id, user_id)
            .await
    }

    pub async fn channel_people(&self, channel_id: Uuid) -> sqlx::Result<Vec<ChannelMember>> {
        self.repo.list_channel_members(channel_id).await
    }

    pub async fn channel_bookmarks(&self, channel_id: Uuid) -> sqlx::Result<Vec<ChannelBookmark>> {
        self.repo.list_channel_bookmarks(channel_id).await
    }

    pub async fn workspace_count(&self) -> sqlx::Result<i64> {
        self.repo.count().await
    }

    pub async fn every_workspace(
        &self,
        limit: i64,
        offset: i64,
    ) -> sqlx::Result<Vec<AdminWorkspace>> {
        self.repo.list_for_instance(limit, offset).await
    }

    pub async fn people_in(&self, workspace_id: Uuid) -> sqlx::Result<Vec<WorkspacePerson>> {
        self.repo.people_for_instance(workspace_id).await
    }

    #[cfg(test)]
    pub fn repo(&self) -> &super::repo::WorkspaceRepo {
        &self.repo
    }
}
