use serde::Serialize;

use crate::blocks::models::Composed;

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct CommandResponse {
    /// `ephemeral` is seen only by whoever ran it; `in_channel` is posted as a
    /// message from the command; `pending` means the answer arrives later as a
    /// `command.response` frame.
    pub response_type: &'static str,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(skip)]
    pub layout: Option<Composed>,
}

impl CommandResponse {
    fn new(response_type: &'static str, text: impl Into<String>) -> Self {
        Self {
            response_type,
            text: text.into(),
            at: None,
            layout: None,
        }
    }

    pub fn ephemeral(text: impl Into<String>) -> Self {
        Self::new("ephemeral", text)
    }

    pub fn ephemeral_at(text: impl Into<String>, at: chrono::DateTime<chrono::Utc>) -> Self {
        Self {
            at: Some(at),
            ..Self::new("ephemeral", text)
        }
    }

    pub fn pending(text: impl Into<String>) -> Self {
        Self::new("pending", text)
    }

    pub fn in_channel(text: impl Into<String>) -> Self {
        Self::new("in_channel", text)
    }

    pub fn answer(response_type: Option<&str>, composed: Composed) -> Self {
        let response = match response_type {
            Some("in_channel") => Self::in_channel(composed.content.clone()),
            _ => Self::ephemeral(composed.content.clone()),
        };
        Self {
            layout: composed.layout.is_some().then_some(composed),
            ..response
        }
    }

    pub fn posted(&self) -> Composed {
        self.layout
            .clone()
            .unwrap_or_else(|| Composed::plain(&self.text))
    }
}
