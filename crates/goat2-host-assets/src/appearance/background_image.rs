//! Background pictures of themes: <dataDir>/settings/theme-backgrounds/bg_<32 hex>.<ext>.
//!
//! The metadata lives in the theme record ([ThemeBackgroundImage]), so history and Revert carry it. File names are
//! random and made here; a theme id never becomes part of a path. One lock covers writing a file, saving its metadata
//! and the cleanup, so a cleanup never sees a file whose metadata is not saved yet.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError, TryLockError};

use goat2_contracts::{
    ClientAppearanceSettings, EnvironmentThemeRecord, THEME_BACKGROUND_MAX_BYTES,
    ThemeBackgroundImage, ThemeBackgroundMime, is_valid_theme_id,
};

use super::AppearanceStore;
use crate::assets::dimensions::sniff_image_dimensions;

/// Most pictures one machine keeps.
pub const MAX_THEME_BACKGROUNDS: usize = 32;
/// Most pixels of a picture: a small file can unpack to a very large one in the window that shows it.
const MAX_PIXELS: u64 = 100_000_000;

const DIR: &str = "theme-backgrounds";

/// The pictures' folder, and the lock over writing, saving and cleaning up.
pub(super) struct BackgroundFiles {
    dir: PathBuf,
    lock: Mutex<()>,
}

impl BackgroundFiles {
    pub(super) fn new(settings_dir: &Path) -> Self {
        Self {
            dir: settings_dir.join(DIR),
            lock: Mutex::new(()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, ()> {
        self.lock.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Why a picture was not saved, removed or found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackgroundError {
    InvalidThemeId,
    /// No custom theme and no environment theme has this id.
    ThemeNotFound,
    TooLarge,
    /// Not a JPEG, PNG or WebP picture with a readable size.
    NotAnImage,
    TooManyPixels,
    /// [MAX_THEME_BACKGROUNDS] other themes have one.
    LimitReached,
    NotSaved(String),
}

/// The picture's type from its first bytes, once its size is known to be sane.
pub fn check_image(bytes: &[u8]) -> Result<ThemeBackgroundMime, BackgroundError> {
    if bytes.len() > THEME_BACKGROUND_MAX_BYTES {
        return Err(BackgroundError::TooLarge);
    }
    let mime = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        ThemeBackgroundMime::Png
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        ThemeBackgroundMime::Jpeg
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        ThemeBackgroundMime::Webp
    } else {
        return Err(BackgroundError::NotAnImage);
    };
    let size = sniff_image_dimensions(bytes).ok_or(BackgroundError::NotAnImage)?;
    if u64::from(size.width) * u64::from(size.height) > MAX_PIXELS {
        return Err(BackgroundError::TooManyPixels);
    }
    Ok(mime)
}

fn live_themes(
    settings: &mut ClientAppearanceSettings,
) -> impl Iterator<Item = &mut EnvironmentThemeRecord> {
    settings
        .environment_theme
        .iter_mut()
        .chain(&mut settings.custom_themes)
}

fn has_theme(settings: &ClientAppearanceSettings, id: &str) -> bool {
    settings
        .environment_theme
        .iter()
        .chain(&settings.custom_themes)
        .any(|t| t.id == id)
}

/// The names of every picture the settings mention, anywhere in them: also in parts a newer build wrote and this
/// one does not read.
fn mentioned_files(settings_json: &str) -> BTreeSet<&str> {
    settings_json
        .match_indices("bg_")
        .filter_map(|(at, _)| {
            let rest = &settings_json[at..];
            let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.'))?;
            Some(&rest[..end])
        })
        .collect()
}

impl AppearanceStore {
    /// Saves bytes as the picture of a saved theme, in place of its earlier one.
    pub fn save_background(
        &self,
        theme_id: &str,
        bytes: &[u8],
    ) -> Result<ThemeBackgroundImage, BackgroundError> {
        if !is_valid_theme_id(theme_id) {
            return Err(BackgroundError::InvalidThemeId);
        }
        let mime = check_image(bytes)?;
        let _guard = self.backgrounds.lock();
        let current = self.read_client();
        if !has_theme(&current, theme_id) {
            return Err(BackgroundError::ThemeNotFound);
        }
        let others: BTreeSet<&str> = current
            .environment_theme
            .iter()
            .chain(&current.custom_themes)
            .filter(|t| t.id != theme_id)
            .filter_map(|t| Some(t.background_image.as_ref()?.file_name.as_str()))
            .collect();
        if others.len() >= MAX_THEME_BACKGROUNDS {
            return Err(BackgroundError::LimitReached);
        }
        let key = uuid::Uuid::new_v4().simple().to_string();
        let image = ThemeBackgroundImage::new(theme_id, &key, mime);
        let path = self.backgrounds.dir.join(&image.file_name);
        self.write_file(&path, bytes)
            .map_err(|e| BackgroundError::NotSaved(e.to_string()))?;
        let mut saved = None;
        let written = self.update_client(|settings| {
            for theme in live_themes(settings).filter(|t| t.id == theme_id) {
                let opacity = theme.background_image.take().and_then(|old| old.opacity);
                let image = ThemeBackgroundImage {
                    opacity,
                    ..image.clone()
                };
                saved = Some(image.clone());
                theme.background_image = Some(image);
            }
        });
        let result = match (written, saved) {
            (Err(why), _) => Err(BackgroundError::NotSaved(why)),
            (Ok(_), None) => Err(BackgroundError::ThemeNotFound),
            (Ok(_), Some(image)) => Ok(image),
        };
        if result.is_err() {
            let _ = std::fs::remove_file(&path);
        } else {
            self.sweep_locked();
        }
        result
    }

    /// Removes a theme's picture, also from the themes a person can go back to. False when there was none.
    pub fn remove_background(&self, theme_id: &str) -> Result<bool, BackgroundError> {
        if !is_valid_theme_id(theme_id) {
            return Err(BackgroundError::InvalidThemeId);
        }
        let _guard = self.backgrounds.lock();
        if !has_theme(&self.read_client(), theme_id) {
            return Err(BackgroundError::ThemeNotFound);
        }
        let mut removed = false;
        self.update_client(|settings| {
            for theme in live_themes(settings).filter(|t| t.id == theme_id) {
                removed |= theme.background_image.take().is_some();
            }
            for theme in settings
                .theme_history
                .iter_mut()
                .filter_map(|s| s.environment_theme.as_mut())
                .filter(|t| t.id == theme_id)
            {
                theme.background_image = None;
            }
        })
        .map_err(BackgroundError::NotSaved)?;
        self.sweep_locked();
        Ok(removed)
    }

    /// The picture of a theme and its bytes. With a key only the picture that key belongs to; None when there is none.
    pub fn read_background(
        &self,
        theme_id: &str,
        key: Option<&str>,
    ) -> Option<(ThemeBackgroundImage, Vec<u8>)> {
        let settings = self.read_client();
        let image = settings
            .environment_theme
            .iter()
            .chain(&settings.custom_themes)
            .filter(|t| t.id == theme_id)
            .filter_map(|t| t.background_image.as_ref())
            .find(|image| {
                // key() accepts only names this host makes, so nothing in the file can point elsewhere.
                image.key().is_some_and(|own| {
                    key.is_none_or(|given| goat2_host_kit::util::token_eq(given, own))
                })
            })?;
        let path = self.backgrounds.dir.join(&image.file_name);
        let meta = std::fs::symlink_metadata(&path).ok()?;
        if !meta.is_file() || meta.len() > THEME_BACKGROUND_MAX_BYTES as u64 {
            return None;
        }
        Some((image.clone(), std::fs::read(&path).ok()?))
    }

    /// Deletes pictures nothing in the settings mentions. Best effort: a file left behind goes next time. Never waits
    /// for an upload being written, which cleans up itself: this also runs where a window's commands are answered.
    pub(super) fn sweep_backgrounds(&self) {
        let _guard = match self.backgrounds.lock.try_lock() {
            Ok(guard) => guard,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => return,
        };
        self.sweep_locked();
    }

    fn sweep_locked(&self) {
        // Only while the file on disk is the state in memory: a missing, unreadable, newer or edited file may name
        // pictures this process does not know about.
        if self.verify_client_disk_exists().is_err() {
            return;
        }
        let Ok(json) = std::fs::read_to_string(self.client_path()) else {
            return;
        };
        let keep = mentioned_files(&json);
        let Ok(entries) = std::fs::read_dir(&self.backgrounds.dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let unused = name
                .to_str()
                .is_some_and(|n| n.starts_with("bg_") && !keep.contains(n));
            if unused && let Err(error) = std::fs::remove_file(entry.path()) {
                tracing::warn!(%error, "an unused theme background could not be deleted");
            }
        }
    }

    fn write_file(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.backgrounds.dir)?;
        if !std::fs::symlink_metadata(&self.backgrounds.dir)?.is_dir() {
            return Err(std::io::Error::other("the pictures folder is not a folder"));
        }
        goat2_host_kit::durable_fs::write_file_atomic_with_mode(path, bytes, 0o600)
    }
}

#[cfg(test)]
#[path = "background_image_tests.rs"]
mod tests;
