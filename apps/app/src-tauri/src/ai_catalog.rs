//! Opt-in interpretation of a catalog query. The catalog still searches and filters real projects.

use k0t1k_core::ai::{Message, Role};
use k0t1k_core::content::ResourceKind;
use tauri::State;

use crate::error::{AppError, CommandResult};
use crate::state::AppState;

fn keywords(text: &str) -> CommandResult<String> {
    let text = text.trim();
    if text.len() > 320
        || text.chars().count() > 80
        || !text.chars().any(char::is_alphanumeric)
        || !text
            .chars()
            .all(|c| c.is_alphanumeric() || " -_+.&'’".contains(c))
    {
        return Err(AppError::new("AI did not return a usable search phrase"));
    }
    Ok(text.to_owned())
}

#[tauri::command]
pub async fn ai_catalog_query(
    state: State<'_, AppState>,
    destination: String,
    model: String,
    phrase: String,
    kind: ResourceKind,
) -> CommandResult<String> {
    let phrase = phrase.trim();
    if phrase.is_empty() || phrase.len() > 1600 || phrase.chars().count() > 400 {
        return Err(AppError::new("Enter a description of up to 400 characters"));
    }
    let kind = match kind {
        ResourceKind::Mod => "mods",
        ResourceKind::ResourcePack => "resource packs",
        ResourceKind::ShaderPack => "shader packs",
        ResourceKind::DataPack => "data packs",
        ResourceKind::Modpack => "modpacks",
        ResourceKind::World => "worlds",
    };
    let messages = [
        Message {
            role: Role::System,
            content: format!(
                "Convert the user's description into one short search phrase for a Minecraft catalog of {kind}. Prefer two to four English keywords, or the exact project name if named. Omit loader, game version and installation instructions (filters are chosen separately). Output only the phrase, not Markdown, explanations, URLs, or quotes."
            ),
        },
        Message {
            role: Role::User,
            content: phrase.to_owned(),
        },
    ];
    let result =
        crate::ai::ask_with_destination(&state, &destination, &model, &messages, 64, None).await?;
    keywords(&result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_single_phrase_and_rejects_links_and_prose() {
        assert_eq!(keywords("  Better F3\n").unwrap(), "Better F3");
        assert_eq!(keywords("distant horizons").unwrap(), "distant horizons");
        for text in [
            "",
            "!!!",
            "```sodium```",
            "https://modrinth.com/",
            "Sodium\nLithium",
            &"x".repeat(81),
        ] {
            assert!(keywords(text).is_err(), "{text}");
        }
    }
}
