use uuid::Uuid;

use crate::authz;
use crate::state::AppState;

#[derive(Debug, Default, PartialEq)]
struct BroadcastMentions {
    channel: bool,
    here: bool,
}

impl BroadcastMentions {
    fn any(&self) -> bool {
        self.channel || self.here
    }
}

pub(crate) fn addressed_text(content: &str, forwarded: bool) -> std::borrow::Cow<'_, str> {
    if !forwarded {
        return std::borrow::Cow::Borrowed(content);
    }
    std::borrow::Cow::Owned(
        content
            .lines()
            .filter(|line| !line.trim_start().starts_with('>'))
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

pub(crate) fn mentions_everyone(content: &str) -> bool {
    extract_broadcast_mentions(content).any()
}

fn extract_broadcast_mentions(content: &str) -> BroadcastMentions {
    let mut found = BroadcastMentions::default();
    for target in mention_targets(content) {
        match target.as_str() {
            "channel" | "everyone" => found.channel = true,
            "here" => found.here = true,
            _ => {}
        }
    }
    for word in ["channel", "everyone", "here"] {
        if !contains_bare_mention(content, word) {
            continue;
        }
        if word == "here" {
            found.here = true;
        } else {
            found.channel = true;
        }
    }
    found
}

fn contains_bare_mention(content: &str, word: &str) -> bool {
    let needle = format!("@{word}");
    let mut from = 0;
    while let Some(offset) = content[from..].find(&needle) {
        let start = from + offset;
        let before_ok = start == 0
            || matches!(
                content[..start].chars().next_back(),
                Some(' ') | Some('\n') | Some('(')
            );
        let after = content[start + needle.len()..].chars().next();
        let after_ok = !matches!(after, Some(c) if c.is_alphanumeric() || c == '_');
        if before_ok && after_ok {
            return true;
        }
        from = start + needle.len();
    }
    false
}

pub(crate) async fn expand_mentions(
    state: &AppState,
    channel_id: Uuid,
    author_id: Uuid,
    content: &str,
) -> Vec<Uuid> {
    let mut mentioned: Vec<Uuid> = extract_mentioned_user_ids(content);
    let broadcast = extract_broadcast_mentions(content);
    let groups = extract_group_mentions(content);
    let here_only = broadcast.here && !broadcast.channel;

    let channel = if broadcast.any() || !groups.is_empty() {
        state
            .workspace_service
            .repo
            .find_channel_by_id(channel_id)
            .await
            .ok()
            .flatten()
    } else {
        None
    };
    let workspace_id = channel.as_ref().map(|c| c.workspace_id);
    let may_broadcast = match &channel {
        Some(channel) if broadcast.any() => authz::can_broadcast(state, channel, author_id)
            .await
            .unwrap_or(false),
        _ => false,
    };

    if may_broadcast {
        let members = state
            .message_repo
            .list_channel_member_ids(channel_id)
            .await
            .unwrap_or_default();

        let online = match (here_only, workspace_id) {
            (true, Some(workspace_id)) => {
                let mut conn = state.redis.clone();
                Some(crate::presence::online_user_ids(&mut conn, workspace_id).await)
            }
            (true, None) => Some(std::collections::HashSet::new()),
            (false, _) => None,
        };

        for member in members {
            let reachable = online.as_ref().is_none_or(|set| set.contains(&member));
            if reachable {
                mentioned.push(member);
            }
        }
    }

    // A group is a shorthand for people, and it reaches them the same way
    // `@channel` does: through the channel. Notifying a member who is not in the
    // channel would tell them a private channel exists and hand them a preview
    // of a message they cannot open.
    if !groups.is_empty() {
        if let Some(workspace_id) = workspace_id {
            let in_group = state
                .group_repo
                .member_ids_for_groups(workspace_id, &groups)
                .await
                .unwrap_or_default();

            if !in_group.is_empty() {
                let in_channel: std::collections::HashSet<Uuid> = state
                    .message_repo
                    .list_channel_member_ids(channel_id)
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .collect();

                mentioned.extend(in_group.into_iter().filter(|id| in_channel.contains(id)));
            }
        }
    }

    mentioned.retain(|id| *id != author_id);
    mentioned.sort();
    mentioned.dedup();
    mentioned
}

fn mention_targets(content: &str) -> Vec<String> {
    let mut targets = Vec::new();
    let mut remaining = content;
    while let Some(at_pos) = remaining.find("@[") {
        remaining = &remaining[at_pos + 2..];
        let Some(label_end) = remaining.find("](") else {
            break;
        };
        remaining = &remaining[label_end + 2..];
        let Some(id_end) = remaining.find(')') else {
            break;
        };
        targets.push(remaining[..id_end].trim().to_string());
        remaining = &remaining[id_end + 1..];
    }
    targets
}

/// Group mentions carry `group:<uuid>` where a user mention carries a bare
/// uuid, so the two parse out of the same `@[label](target)` form without either
/// one having to know about the other.
fn extract_group_mentions(content: &str) -> Vec<Uuid> {
    let mut ids: Vec<Uuid> = mention_targets(content)
        .into_iter()
        .filter_map(|target| {
            target
                .strip_prefix("group:")
                .and_then(|id| Uuid::parse_str(id).ok())
        })
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

pub(crate) fn extract_mentioned_user_ids(content: &str) -> Vec<Uuid> {
    let mut ids = Vec::new();
    let mut remaining = content;
    while let Some(at_pos) = remaining.find("@[") {
        remaining = &remaining[at_pos + 2..];
        let Some(label_end) = remaining.find("](") else {
            break;
        };
        remaining = &remaining[label_end + 2..];
        let Some(id_end) = remaining.find(')') else {
            break;
        };
        let id_str = remaining[..id_end].trim();
        if let Ok(uuid) = Uuid::parse_str(id_str) {
            ids.push(uuid);
        }
        remaining = &remaining[id_end + 1..];
    }
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_forward_is_addressed_only_by_its_own_words() {
        let body = "fyi @[ana](11111111-1111-1111-1111-111111111111)\n\n> **Bo** in #ops:\n> @channel deploy\n>   @[ivo](22222222-2222-2222-2222-222222222222)";
        let addressed = addressed_text(body, true);
        assert!(!mentions_everyone(&addressed));
        assert_eq!(
            extract_mentioned_user_ids(&addressed),
            vec![Uuid::parse_str("11111111-1111-1111-1111-111111111111").unwrap()]
        );
        assert!(mentions_everyone(&addressed_text(body, false)));
    }

    #[test]
    fn broadcast_mentions_are_recognised_by_their_target() {
        let channel = extract_broadcast_mentions("heads up @[channel](channel)");
        assert_eq!(
            channel,
            BroadcastMentions {
                channel: true,
                here: false
            }
        );

        let everyone = extract_broadcast_mentions("@[everyone](everyone) ship it");
        assert!(everyone.channel, "@everyone reaches the whole channel");

        let here = extract_broadcast_mentions("@[here](here) quick question");
        assert_eq!(
            here,
            BroadcastMentions {
                channel: false,
                here: true
            }
        );
    }

    #[test]
    fn a_typed_broadcast_counts_even_without_picking_it_from_the_dropdown() {
        assert!(extract_broadcast_mentions("@channel standup in 5").channel);
        assert!(extract_broadcast_mentions("ping @here please").here);
        assert!(extract_broadcast_mentions("(@everyone)").channel);
    }

    #[test]
    fn lookalikes_and_user_mentions_are_not_broadcasts() {
        let user = format!("@[Alice]({})", Uuid::new_v4());
        assert!(!extract_broadcast_mentions(&user).any());
        assert!(!extract_broadcast_mentions("email me at here@example.com").any());
        assert!(!extract_broadcast_mentions("we have many @channels").any());
        assert!(!extract_broadcast_mentions("mail@hereafter.io").any());
    }
}
