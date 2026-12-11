//! Checks the person's `update_appearance` change (Settings > Appearance) before anything is written:
//! a known theme mode, a well-formed palette id and bounded imported themes with safe colors and
//! sanitized CSS. Messages name the field, never the value.

use std::collections::BTreeSet;

use goat2_contracts::{
    AppearanceThemeColors, ClientAppearancePatch, ClientAppearanceSettings, EnvironmentThemeRecord,
    MAX_CUSTOM_THEMES, MAX_THEME_COLOR_ROLES,
};

use crate::appearance::AppearanceStore;
use crate::appearance::sanitizer;
use goat2_host_kit::appearance_review;

/// Theme modes Settings > Appearance offers.
const THEME_MODES: [&str; 3] = ["system", "light", "dark"];
/// Longest theme id, as `appearance.theme_set` takes it.
const MAX_THEME_ID_BYTES: usize = 128;
/// Longest theme label, in characters.
const MAX_THEME_LABEL_CHARS: usize = 128;
/// Longest color value, as the client's import accepts it.
const MAX_THEME_COLOR_BYTES: usize = 64;
/// Longest `updatedAt` timestamp.
const MAX_UPDATED_AT_BYTES: usize = 64;

/// Why [AppearanceStore::update_person_appearance] wrote nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppearanceUpdateError {
    /// A field is invalid (unknown theme mode, malformed id, unsafe color or CSS, too many themes);
    /// the message names the field, never the value.
    Invalid(String),
    /// The settings file is frozen (newer schema, unreadable), changed on disk, or the write failed.
    NotSaved(String),
}

impl AppearanceStore {
    /// Save the person's Settings > Appearance change (`update_appearance`): only the theme mode,
    /// the active palette and the imported themes, each checked first ([checked_client_patch]). The
    /// agent-owned environment theme and machine color and any unknown fields stay as saved. A saved
    /// change reaches every [AppearanceStore::watch_client] receiver.
    pub fn update_person_appearance(
        &self,
        patch: ClientAppearancePatch,
    ) -> Result<ClientAppearanceSettings, AppearanceUpdateError> {
        let patch = checked_client_patch(patch).map_err(AppearanceUpdateError::Invalid)?;
        let mut refused: Option<String> = None;
        let saved = self
            .update_client(|settings| {
                let mut next = settings.clone();
                let now = chrono::Utc::now();
                // A review whose deadline passed is settled before anything else.
                appearance_review::settle_expired(&mut next, now);
                if let Some(mode) = patch.theme_mode {
                    next.theme_mode = mode;
                }
                if let Some(theme_id) = patch.theme_id
                    && next.theme_id != theme_id
                {
                    next.theme_id = theme_id;
                    // The person chose a palette: an open agent review closes, its baseline stays.
                    appearance_review::close_review_for_person_choice(&mut next);
                }
                if let Some(themes) = patch.custom_themes {
                    next.custom_themes = themes;
                }
                if let Some(action) = patch.theme_action {
                    let new_id = || uuid::Uuid::new_v4().to_string();
                    if let Err(why) =
                        appearance_review::apply_person_action(&mut next, action, now, new_id)
                    {
                        refused = Some(why.to_string());
                        return;
                    }
                    if next.custom_themes.len() > MAX_CUSTOM_THEMES {
                        refused = Some(format!("at most {MAX_CUSTOM_THEMES} custom themes"));
                        return;
                    }
                }
                *settings = next;
            })
            .map_err(AppearanceUpdateError::NotSaved)?;
        match refused {
            Some(why) => Err(AppearanceUpdateError::Invalid(why)),
            None => Ok(saved),
        }
    }
}

/// The patch ready to save: `themeId` trimmed (a blank id clears the palette) and each theme's CSS
/// replaced by its sanitized form; or why it is refused.
pub fn checked_client_patch(
    mut patch: ClientAppearancePatch,
) -> Result<ClientAppearancePatch, String> {
    if let Some(mode) = &patch.theme_mode
        && !THEME_MODES.contains(&mode.as_str())
    {
        return Err("themeMode must be system, light or dark".into());
    }
    if let Some(Some(id)) = &patch.theme_id {
        let trimmed = id.trim();
        if trimmed.is_empty() {
            patch.theme_id = Some(None);
        } else if !valid_theme_id(trimmed) {
            return Err(invalid_id("themeId"));
        } else if trimmed.len() != id.len() {
            patch.theme_id = Some(Some(trimmed.to_owned()));
        }
    }
    if let Some(goat2_contracts::AppearanceThemeAction::Keep {
        save_as: Some(save_as),
        ..
    }) = &mut patch.theme_action
    {
        let id = save_as.id.trim();
        if !valid_theme_id(id) {
            return Err(invalid_id("themeAction.saveAs.id"));
        }
        save_as.id = id.to_owned();
        let label = save_as.label.trim();
        if label.is_empty()
            || label.chars().count() > MAX_THEME_LABEL_CHARS
            || label.chars().any(char::is_control)
        {
            return Err(format!(
                "themeAction.saveAs.label must be 1 to {MAX_THEME_LABEL_CHARS} printable characters"
            ));
        }
        save_as.label = label.to_owned();
    }
    if let Some(goat2_contracts::AppearanceThemeAction::Restore { snapshot_id }) =
        &patch.theme_action
        && (snapshot_id.is_empty() || snapshot_id.len() > MAX_THEME_ID_BYTES)
    {
        return Err("themeAction.snapshotId must be 1 to 128 bytes".into());
    }
    if let Some(themes) = &mut patch.custom_themes {
        if themes.len() > MAX_CUSTOM_THEMES {
            return Err(format!("at most {MAX_CUSTOM_THEMES} custom themes"));
        }
        let mut ids = BTreeSet::new();
        for (index, theme) in themes.iter_mut().enumerate() {
            check_theme(theme).map_err(|why| format!("customThemes[{index}]: {why}"))?;
            if !ids.insert(theme.id.clone()) {
                return Err(format!("customThemes[{index}]: duplicate theme id"));
            }
        }
    }
    Ok(patch)
}

fn check_theme(theme: &mut EnvironmentThemeRecord) -> Result<(), String> {
    if !valid_theme_id(&theme.id) {
        return Err(invalid_id("id"));
    }
    let label = theme.label.trim();
    if label.is_empty()
        || label.chars().count() > MAX_THEME_LABEL_CHARS
        || label.chars().any(char::is_control)
    {
        return Err(format!(
            "label must be 1 to {MAX_THEME_LABEL_CHARS} printable characters"
        ));
    }
    if theme.appearance != "light" && theme.appearance != "dark" {
        return Err("appearance must be light or dark".into());
    }
    check_colors("colors", &mut theme.colors)?;
    if let Some(variants) = &mut theme.variants {
        if let Some(light) = &mut variants.light {
            check_colors("variants.light", light)?;
        }
        if let Some(dark) = &mut variants.dark {
            check_colors("variants.dark", dark)?;
        }
    }
    theme.css = match theme.css.take() {
        Some(css) if !css.trim().is_empty() => Some(
            sanitizer::sanitize_css(&css)
                .map_err(|rejection| format!("css: {}", rejection.code))?,
        ),
        _ => None,
    };
    if theme.updated_at.len() > MAX_UPDATED_AT_BYTES
        || chrono::DateTime::parse_from_rfc3339(&theme.updated_at).is_err()
    {
        return Err("updatedAt must be an RFC 3339 timestamp".into());
    }
    Ok(())
}

/// Bounds and checks one color map. Roles whose names no client can apply (anything but ASCII letters,
/// digits, hyphens and underscores, such as an editor's `editor.background`) are dropped first: the
/// theme importer keeps every key of an imported file, and refusing them would refuse the whole save.
fn check_colors(field: &str, colors: &mut AppearanceThemeColors) -> Result<(), String> {
    if colors.len() > MAX_THEME_COLOR_ROLES {
        return Err(format!(
            "{field}: at most {MAX_THEME_COLOR_ROLES} color roles"
        ));
    }
    colors.retain(|role, _| usable_color_role(role));
    if colors
        .iter()
        .any(|(role, value)| role.len() > MAX_THEME_ID_BYTES || value.len() > MAX_THEME_COLOR_BYTES)
    {
        return Err(format!("{field}: a color role or value is too long"));
    }
    sanitizer::validate_theme_color_syntax(colors)
        .map_err(|rejection| format!("{field}: {}", rejection.code))
}

/// A color role name a theme can apply: the names the sanitizer accepts, within the id length bound.
fn usable_color_role(role: &str) -> bool {
    valid_theme_id(role)
}

fn valid_theme_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_THEME_ID_BYTES
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn invalid_id(field: &str) -> String {
    format!(
        "{field} must be 1 to {MAX_THEME_ID_BYTES} ASCII letters, digits, hyphens or underscores"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn theme(id: &str) -> EnvironmentThemeRecord {
        EnvironmentThemeRecord {
            id: id.into(),
            label: "Dusk".into(),
            appearance: "dark".into(),
            colors: [("canvas", "#101014"), ("text", "#f5f5f5")]
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect(),
            variants: None,
            css: None,
            updated_at: "2026-12-08T00:00:00.000Z".into(),
        }
    }

    fn themes(n: usize) -> ClientAppearancePatch {
        ClientAppearancePatch {
            custom_themes: Some((0..n).map(|i| theme(&format!("custom-{i}"))).collect()),
            ..Default::default()
        }
    }

    #[test]
    fn custom_theme_count_is_bounded_at_the_limit() {
        assert!(checked_client_patch(themes(MAX_CUSTOM_THEMES)).is_ok());
        let refused = checked_client_patch(themes(MAX_CUSTOM_THEMES + 1)).unwrap_err();
        assert_eq!(
            refused,
            format!("at most {MAX_CUSTOM_THEMES} custom themes")
        );
    }

    #[test]
    fn imported_themes_are_checked_for_safety_not_contrast() {
        // A low-contrast palette the person chose stays theirs; agent writes keep the contrast gate.
        let mut low = theme("custom-low");
        low.colors.insert("text".into(), "#151519".into());
        assert!(sanitizer::validate_theme_colors(&low.colors).is_err());
        let patch = ClientAppearancePatch {
            custom_themes: Some(vec![low]),
            ..Default::default()
        };
        assert!(checked_client_patch(patch).is_ok());
    }

    #[test]
    fn color_roles_no_theme_can_apply_are_dropped_and_the_theme_is_kept() {
        let mut imported = theme("custom-editor");
        imported
            .colors
            .insert("editor.background".into(), "#1e1e1e".into());
        imported
            .colors
            .insert("tab border".into(), "#333333".into());
        imported.variants = Some(goat2_contracts::EnvironmentThemeVariants {
            light: Some(
                [
                    ("canvas", "#fafafa"),
                    ("text", "#111111"),
                    ("list.hover", "#eeeeee"),
                ]
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect(),
            ),
            dark: None,
        });
        let saved = checked_client_patch(ClientAppearancePatch {
            custom_themes: Some(vec![imported]),
            ..Default::default()
        })
        .expect("a theme with extra editor roles is saved");
        let saved = &saved.custom_themes.unwrap()[0];
        let roles: Vec<&str> = saved.colors.keys().map(String::as_str).collect();
        assert_eq!(roles, ["canvas", "text"]);
        let light = saved.variants.as_ref().unwrap().light.as_ref().unwrap();
        assert_eq!(
            light.keys().map(String::as_str).collect::<Vec<_>>(),
            ["canvas", "text"]
        );
    }

    #[test]
    fn theme_id_is_trimmed_and_a_blank_id_clears() {
        let saved = |id: &str| {
            checked_client_patch(ClientAppearancePatch {
                theme_id: Some(Some(id.into())),
                ..Default::default()
            })
            .unwrap()
            .theme_id
        };
        assert_eq!(saved("  grove "), Some(Some("grove".into())));
        assert_eq!(saved(" "), Some(None));
        assert_eq!(saved(""), Some(None));
    }

    #[test]
    fn theme_css_is_sanitized_or_refused() {
        let mut styled = theme("custom-styled");
        styled.css =
            Some("/* note */ .banner { color: #ffffff; background-color: #000000; }".into());
        let saved = checked_client_patch(ClientAppearancePatch {
            custom_themes: Some(vec![styled]),
            ..Default::default()
        })
        .unwrap();
        let css = saved.custom_themes.unwrap()[0].css.clone().unwrap();
        assert!(!css.contains("note"), "{css}");
        let mut remote = theme("custom-remote");
        remote.css = Some(".banner { background-image: url(https://example.com/x.png); }".into());
        let refused = checked_client_patch(ClientAppearancePatch {
            custom_themes: Some(vec![remote]),
            ..Default::default()
        })
        .unwrap_err();
        assert_eq!(refused, "customThemes[0]: css: DISALLOWED_RESOURCE_URL");
    }
}
