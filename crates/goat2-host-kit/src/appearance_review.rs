//! Pure transitions of the agent theme review and theme history (Settings > Appearance).
//!
//! Every function here edits a [ClientAppearanceSettings] in memory; the host runs it inside one
//! `AppearanceStore::update_client` call, so each transition is atomic against the file and every
//! watcher. Rules (devlog `2026-12-11-prompt-theme-layout-slots-safe-recovery.md`, D3):
//!
//! - An agent write with no review open snapshots the current confirmed state (the baseline) into
//!   history and opens a review with a hard deadline [THEME_REVIEW_SECONDS] away.
//! - An agent write while a review is open keeps the baseline and the deadline; only the
//!   generation moves on. The unconfirmed interim state never enters history.
//! - Every transition first settles a review whose deadline passed ([settle_expired]).
//! - The baseline is restored only while the state on screen is still the one the review applied;
//!   if anything else changed it, the review just closes, so a newer change is never overwritten.
//! - Keep and revert carry the review generation; a stale one changes nothing.

use chrono::{DateTime, Duration, SecondsFormat, Utc};
use goat2_contracts::{
    AppearanceLayoutSlots, AppearanceReviewApplied, AppearanceThemeAction, AppearanceThemeReview,
    AppearanceThemeSnapshot, CUSTOM_THEMES_CSS_MAX_BYTES, ClientAppearanceSettings,
    EnvironmentThemeRecord, MAX_THEME_HISTORY, THEME_REVIEW_SECONDS, ThemeBackgroundImage,
    merge_person_layout,
};

/// What an agent's `appearance.theme_set` changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentAppearanceWrite {
    /// `Some(Some(theme))` publishes and selects a theme, `Some(None)` clears it, `None` leaves it.
    pub theme: Option<Option<EnvironmentThemeRecord>>,
    /// `Some(layout)` replaces the layout (an empty one is the default), `None` leaves it.
    pub layout: Option<AppearanceLayoutSlots>,
}

/// Why a person's action wrote nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThemeActionError {
    /// No history entry has that id.
    UnknownSnapshot,
    /// Save preset needs an environment theme on screen.
    NothingToSave,
}

impl std::fmt::Display for ThemeActionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::UnknownSnapshot => "themeAction.snapshotId names no saved theme",
            Self::NothingToSave => "themeAction.saveAs needs an environment theme on screen",
        })
    }
}

/// Most bytes the settings may take as JSON after a person's save; what agents add later (history, one theme)
/// still fits one frame ([goat2_contracts::limits::HOST_FRAME_MAX_BYTES]).
const MAX_SETTINGS_JSON_BYTES: usize = 6 * 1024 * 1024;

/// The picture this machine keeps for a theme id: the environment theme's, else the custom theme's.
fn stored_picture(settings: &ClientAppearanceSettings, id: &str) -> Option<ThemeBackgroundImage> {
    settings
        .environment_theme
        .iter()
        .chain(&settings.custom_themes)
        .filter(|t| t.id == id)
        .find_map(|t| t.background_image.clone())
}

fn stamp(now: DateTime<Utc>) -> String {
    now.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn parse(at: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(at)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

fn layout_or_none(layout: Option<AppearanceLayoutSlots>) -> Option<AppearanceLayoutSlots> {
    layout.filter(|l| !l.is_empty())
}

/// What is on screen now, as a review compares it.
pub fn applied_state(settings: &ClientAppearanceSettings) -> AppearanceReviewApplied {
    AppearanceReviewApplied {
        theme_id: settings.theme_id.clone(),
        environment_theme_updated_at: settings
            .environment_theme
            .as_ref()
            .map(|t| t.updated_at.clone()),
        layout: layout_or_none(settings.layout.clone()),
    }
}

fn snapshot_of(
    settings: &ClientAppearanceSettings,
    id: String,
    now: DateTime<Utc>,
) -> AppearanceThemeSnapshot {
    AppearanceThemeSnapshot {
        id,
        saved_at: stamp(now),
        theme_id: settings.theme_id.clone(),
        environment_theme: settings.environment_theme.clone(),
        layout: layout_or_none(settings.layout.clone()),
    }
}

fn same_look(a: &AppearanceThemeSnapshot, b: &AppearanceThemeSnapshot) -> bool {
    a.theme_id == b.theme_id && a.environment_theme == b.environment_theme && a.layout == b.layout
}

fn push_history(settings: &mut ClientAppearanceSettings, snapshot: AppearanceThemeSnapshot) {
    if settings
        .theme_history
        .first()
        .is_some_and(|top| same_look(top, &snapshot))
    {
        return;
    }
    settings.theme_history.insert(0, snapshot);
    settings.theme_history.truncate(MAX_THEME_HISTORY);
}

fn take_snapshot(
    settings: &mut ClientAppearanceSettings,
    id: &str,
) -> Option<AppearanceThemeSnapshot> {
    let index = settings.theme_history.iter().position(|s| s.id == id)?;
    Some(settings.theme_history.remove(index))
}

fn put_back(settings: &mut ClientAppearanceSettings, snapshot: AppearanceThemeSnapshot) {
    settings.theme_id = snapshot.theme_id;
    settings.environment_theme = snapshot.environment_theme;
    settings.layout = layout_or_none(snapshot.layout);
}

/// Restores the review's baseline while the screen still shows what the review applied, then
/// closes the review. Returns true when anything changed.
fn revert_review(settings: &mut ClientAppearanceSettings) -> bool {
    let Some(review) = settings.theme_review.take() else {
        return false;
    };
    if applied_state(settings) == review.applied
        && let Some(baseline) = take_snapshot(settings, &review.snapshot_id)
    {
        put_back(settings, baseline);
    }
    true
}

/// When a review's deadline has passed: revert it (see [revert_review]). Returns true when anything
/// changed. A review whose deadline does not parse is treated as expired.
pub fn settle_expired(settings: &mut ClientAppearanceSettings, now: DateTime<Utc>) -> bool {
    let due = match &settings.theme_review {
        None => return false,
        Some(review) => parse(&review.expires_at).is_none_or(|at| at <= now),
    };
    due && revert_review(settings)
}

/// When the open review (if any) expires.
pub fn review_deadline(settings: &ClientAppearanceSettings) -> Option<DateTime<Utc>> {
    settings
        .theme_review
        .as_ref()
        .map(|r| parse(&r.expires_at).unwrap_or(DateTime::<Utc>::MIN_UTC))
}

/// Applies an agent's change and opens (or continues) the review. Returns the review.
pub fn apply_agent_write(
    settings: &mut ClientAppearanceSettings,
    write: AgentAppearanceWrite,
    now: DateTime<Utc>,
    new_id: impl FnOnce() -> String,
) -> AppearanceThemeReview {
    settle_expired(settings, now);
    let (snapshot_id, expires_at) = match &settings.theme_review {
        Some(open) => (open.snapshot_id.clone(), open.expires_at.clone()),
        None => {
            let id = new_id();
            let baseline = snapshot_of(settings, id.clone(), now);
            // The baseline always enters history, even when it looks like the top entry, so the
            // review can take it back out without touching an older entry.
            settings.theme_history.insert(0, baseline);
            settings.theme_history.truncate(MAX_THEME_HISTORY);
            (id, stamp(now + Duration::seconds(THEME_REVIEW_SECONDS)))
        }
    };
    if let Some(theme) = write.theme {
        match theme {
            Some(mut theme) => {
                theme.background_image = stored_picture(settings, &theme.id);
                settings.theme_id = Some(theme.id.clone());
                settings.environment_theme = Some(theme);
            }
            None => {
                if let Some(old) = settings.environment_theme.take()
                    && settings.theme_id.as_deref() == Some(old.id.as_str())
                {
                    settings.theme_id = None;
                }
            }
        }
    }
    if let Some(layout) = write.layout {
        settings.layout = layout_or_none(Some(layout));
    }
    settings.theme_review_generation = settings.theme_review_generation.wrapping_add(1).max(1);
    let review = AppearanceThemeReview {
        generation: settings.theme_review_generation,
        snapshot_id,
        expires_at,
        applied: applied_state(settings),
    };
    settings.theme_review = Some(review.clone());
    review
}

/// A person changed the selected palette (`update_appearance` `themeId`): they chose, so an open
/// review closes; its baseline stays in history.
pub fn close_review_for_person_choice(settings: &mut ClientAppearanceSettings) {
    settings.theme_review = None;
}

/// Runs a person's [AppearanceThemeAction]. Ok(true) when anything changed, Ok(false) for a stale
/// keep or revert (the caller answers with the current value).
pub fn apply_person_action(
    settings: &mut ClientAppearanceSettings,
    action: AppearanceThemeAction,
    now: DateTime<Utc>,
    new_id: impl FnOnce() -> String,
) -> Result<bool, ThemeActionError> {
    let settled = settle_expired(settings, now);
    let open_generation = settings.theme_review.as_ref().map(|r| r.generation);
    match action {
        AppearanceThemeAction::Keep {
            generation,
            save_as,
        } => {
            if open_generation != Some(generation) {
                return Ok(settled);
            }
            if let Some(save_as) = save_as {
                let Some(theme) = settings.environment_theme.clone() else {
                    return Err(ThemeActionError::NothingToSave);
                };
                let background_image = theme
                    .background_image
                    .as_ref()
                    .and_then(|picture| picture.for_theme(&save_as.id))
                    .or_else(|| stored_picture(settings, &save_as.id));
                let copy = EnvironmentThemeRecord {
                    background_image,
                    id: save_as.id,
                    label: save_as.label,
                    updated_at: stamp(now),
                    ..theme
                };
                settings.custom_themes.retain(|t| t.id != copy.id);
                settings.custom_themes.push(copy);
            }
            settings.theme_review = None;
            Ok(true)
        }
        AppearanceThemeAction::Revert { generation } => {
            if open_generation != Some(generation) {
                return Ok(settled);
            }
            Ok(revert_review(settings))
        }
        AppearanceThemeAction::Restore { snapshot_id } => {
            let reviewing = settings.theme_review.take().is_some();
            let Some(target) = take_snapshot(settings, &snapshot_id) else {
                return Err(ThemeActionError::UnknownSnapshot);
            };
            if !reviewing {
                // The current look is confirmed: keep it reachable. (An unconfirmed one is not.)
                push_history(settings, snapshot_of(settings, new_id(), now));
            }
            put_back(settings, target);
            Ok(true)
        }
        AppearanceThemeAction::ResetToDefault => {
            let reviewing = settings.theme_review.take().is_some();
            let is_default = settings.environment_theme.is_none()
                && settings.theme_id.is_none()
                && layout_or_none(settings.layout.clone()).is_none();
            if !reviewing && !is_default {
                push_history(settings, snapshot_of(settings, new_id(), now));
            }
            settings.environment_theme = None;
            settings.theme_id = None;
            settings.layout = None;
            Ok(reviewing || !is_default || settled)
        }
    }
}

/// Checks the bounds of a person's `themeAction` (a Save preset id and label, a snapshot id) and trims them.
pub fn check_theme_action(action: &mut AppearanceThemeAction) -> Result<(), String> {
    match action {
        AppearanceThemeAction::Keep {
            save_as: Some(save_as),
            ..
        } => {
            let id = save_as.id.trim();
            if id.is_empty()
                || id.len() > 128
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            {
                return Err("themeAction.saveAs.id must be 1 to 128 ASCII letters, digits, hyphens or underscores".into());
            }
            let label = save_as.label.trim();
            if label.is_empty()
                || label.chars().count() > 128
                || label.chars().any(char::is_control)
            {
                return Err(
                    "themeAction.saveAs.label must be 1 to 128 printable characters".into(),
                );
            }
            save_as.id = id.to_owned();
            save_as.label = label.to_owned();
        }
        AppearanceThemeAction::Restore { snapshot_id }
            if snapshot_id.is_empty() || snapshot_id.len() > 128 =>
        {
            return Err("themeAction.snapshotId must be 1 to 128 bytes".into());
        }
        _ => {}
    }
    Ok(())
}

/// Applies a person's checked `update_appearance` (mode, palette, imported themes, then any `themeAction`) in one
/// step: a passed deadline is settled first, a palette choice closes an open review, and a refused action leaves
/// `settings` exactly as it was.
pub fn apply_person_patch(
    settings: &mut ClientAppearanceSettings,
    patch: goat2_contracts::ClientAppearancePatch,
    now: DateTime<Utc>,
    new_id: impl FnOnce() -> String,
) -> Result<(), String> {
    let mut next = settings.clone();
    settle_expired(&mut next, now);
    let mut custom_themes_changed = false;
    if let Some(mode) = patch.theme_mode {
        next.theme_mode = mode;
    }
    if let Some(theme_id) = patch.theme_id
        && next.theme_id != theme_id
    {
        next.theme_id = theme_id;
        close_review_for_person_choice(&mut next);
    }
    if let Some(themes) = patch.custom_themes {
        next.custom_themes = with_stored_pictures(themes, settings);
        custom_themes_changed = true;
    }
    if let Some(change) = &patch.layout {
        apply_person_layout(&mut next, change);
    }
    if let Some(action) = patch.theme_action {
        custom_themes_changed |= matches!(
            action,
            AppearanceThemeAction::Keep {
                save_as: Some(_),
                ..
            }
        );
        apply_person_action(&mut next, action, now, new_id).map_err(|why| why.to_string())?;
        if next.custom_themes.len() > goat2_contracts::MAX_CUSTOM_THEMES {
            return Err(format!(
                "at most {} custom themes",
                goat2_contracts::MAX_CUSTOM_THEMES
            ));
        }
    }
    if custom_themes_changed {
        check_total_size(&next, settings)?;
    }
    *settings = next;
    Ok(())
}

/// The themes a client sent, each with the picture this host keeps for it. A client may change only the opacity;
/// leaving the picture out, as clients that do not know it do, keeps it.
fn with_stored_pictures(
    mut themes: Vec<EnvironmentThemeRecord>,
    settings: &ClientAppearanceSettings,
) -> Vec<EnvironmentThemeRecord> {
    let stored: std::collections::BTreeMap<&str, &ThemeBackgroundImage> = settings
        .custom_themes
        .iter()
        .filter_map(|t| Some((t.id.as_str(), t.background_image.as_ref()?)))
        .collect();
    for theme in &mut themes {
        let sent = theme.background_image.take();
        theme.background_image = stored.get(theme.id.as_str()).map(|picture| {
            let mut picture = (*picture).clone();
            if let Some(sent) = sent {
                picture.opacity = sent.opacity.and_then(|o| o.checked());
            }
            picture
        });
    }
    themes
}

/// A person's own layout change. During an open review it also goes into the look Revert returns to, and the
/// review goes on; a review whose look something else already changed is left as it is.
fn apply_person_layout(settings: &mut ClientAppearanceSettings, change: &AppearanceLayoutSlots) {
    let still_reviewed = settings
        .theme_review
        .as_ref()
        .filter(|review| applied_state(settings) == review.applied)
        .map(|review| review.snapshot_id.clone());
    settings.layout = merge_person_layout(settings.layout.as_ref(), change);
    let Some(baseline_id) = still_reviewed else {
        return;
    };
    if let Some(baseline) = settings
        .theme_history
        .iter_mut()
        .find(|snapshot| snapshot.id == baseline_id)
    {
        baseline.layout = merge_person_layout(baseline.layout.as_ref(), change);
    }
    let applied = applied_state(settings);
    if let Some(review) = &mut settings.theme_review {
        review.applied = applied;
    }
}

/// Bytes of the saved themes' CSS, and of all settings as JSON.
fn sizes(settings: &ClientAppearanceSettings) -> (usize, usize) {
    let css = settings
        .custom_themes
        .iter()
        .filter_map(|t| t.css.as_ref().map(String::len))
        .sum();
    let json = serde_json::to_vec(settings).map_or(usize::MAX, |bytes| bytes.len());
    (css, json)
}

/// Refuses a save above the limits, unless it makes the themes of someone already above them smaller.
fn check_total_size(
    next: &ClientAppearanceSettings,
    current: &ClientAppearanceSettings,
) -> Result<(), String> {
    let (css, json) = sizes(next);
    if css > CUSTOM_THEMES_CSS_MAX_BYTES || json > MAX_SETTINGS_JSON_BYTES {
        let (css_now, json_now) = sizes(current);
        if css <= css_now && json < json_now {
            return Ok(());
        }
        return Err(
            "customThemes: the saved themes are too large together; remove one first".into(),
        );
    }
    Ok(())
}

/// Reverts a review at its deadline: sleeps until `deadline`, then calls `settle` (which reverts what is due and
/// returns the next open deadline) until no review is open. A failing `settle` (the settings file cannot be written)
/// is retried with a backoff of 1 s doubling to at most 60 s for as long as the review stays open: an agent's look
/// never outlives its deadline just because the disk was briefly unavailable.
pub async fn run_review_timer(
    mut deadline: DateTime<Utc>,
    settle: impl Fn() -> Result<Option<DateTime<Utc>>, String>,
) {
    let mut failures = 0u32;
    loop {
        let wait = (deadline - Utc::now()).to_std().unwrap_or_default();
        tokio::time::sleep(wait + std::time::Duration::from_millis(20)).await;
        match settle() {
            Ok(Some(next)) if next > Utc::now() => {
                failures = 0;
                deadline = next;
            }
            // Still due (a write raced the deadline): settle again shortly.
            Ok(Some(_)) => deadline = Utc::now() + Duration::milliseconds(200),
            Ok(None) => return,
            Err(error) => {
                failures = failures.saturating_add(1);
                tracing::warn!(%error, failures, "appearance review could not be reverted yet; retrying");
                deadline = Utc::now() + retry_delay(failures);
            }
        }
    }
}

/// 1 s, 2 s, 4 s, ... capped at 60 s.
fn retry_delay(failures: u32) -> Duration {
    Duration::seconds(1i64 << failures.saturating_sub(1).min(6)).min(Duration::seconds(60))
}

#[cfg(test)]
#[path = "appearance_review_tests.rs"]
mod tests;
