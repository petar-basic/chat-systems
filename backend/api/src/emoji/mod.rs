pub mod repo;
pub mod routes;
pub mod standard;

use uuid::Uuid;

use shared_common::errors::{AppError, AppResult};

use self::standard::shadows_a_standard_emoji;

/// An emoji is a 128px image in a message list, not a file share. The limit is
/// what keeps somebody from using the picker as free storage.
pub const MAX_EMOJI_BYTES: u64 = 256 * 1024;

pub fn storage_key(workspace_id: Uuid, content_type: &str) -> String {
    let extension = match content_type {
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/jpeg" => "jpg",
        _ => "png",
    };
    format!("emoji/{workspace_id}/{}.{extension}", Uuid::new_v4())
}

pub fn validate_name(name: &str) -> AppResult<String> {
    let name = name.trim().trim_matches(':').to_lowercase();

    if name.len() < 2 || name.len() > 32 {
        return Err(AppError::Validation(
            "An emoji name is 2 to 32 characters".into(),
        ));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
    {
        return Err(AppError::Validation(
            "An emoji name uses lowercase letters, digits, underscores and dashes".into(),
        ));
    }
    if shadows_a_standard_emoji(&name) {
        return Err(AppError::Validation(format!(
            ":{name}: is a standard emoji on this instance"
        )));
    }

    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_normalized_the_way_people_type_it() {
        assert_eq!(validate_name(":ShipIt:").expect("valid"), "shipit");
        assert_eq!(
            validate_name("  party_parrot  ").expect("valid"),
            "party_parrot"
        );
    }

    #[test]
    fn a_custom_emoji_cannot_shadow_one_the_composer_already_resolves() {
        assert!(validate_name("smile").is_err());
        assert!(validate_name(":joy:").is_err());
        assert!(validate_name("shipit").is_ok());
    }

    #[test]
    fn the_key_names_the_image_type_for_storage_that_keeps_none() {
        let ws = Uuid::new_v4();
        assert!(storage_key(ws, "image/gif").ends_with(".gif"));
        assert!(storage_key(ws, "image/jpeg").ends_with(".jpg"));
        assert!(storage_key(ws, "image/png").starts_with(&format!("emoji/{ws}/")));
    }

    #[test]
    fn a_name_that_would_never_parse_as_a_shortcode_is_refused() {
        assert!(validate_name("a").is_err());
        assert!(validate_name("with space").is_err());
        assert!(validate_name("emoji!").is_err());
        assert!(validate_name(&"x".repeat(33)).is_err());
    }
}
