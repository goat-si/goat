//! Persistent speech model selection.
use serde::{Deserialize, Serialize};
use std::{io::Write, path::Path};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeechSettings {
    pub model_id: String,
    pub acceleration: SpeechAcceleration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SpeechAcceleration {
    Auto,
    Cpu,
}

impl Default for SpeechSettings {
    fn default() -> Self {
        Self {
            model_id: super::catalog::DEFAULT_MODEL_ID.to_owned(),
            acceleration: SpeechAcceleration::Auto,
        }
    }
}

impl SpeechSettings {
    pub fn load(data_dir: &Path) -> Result<Self, std::io::Error> {
        let bytes = match std::fs::read(data_dir.join("speech/settings.json")) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(err) => return Err(err),
        };
        serde_json::from_slice(&bytes)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))
    }

    pub fn save(&self, data_dir: &Path) -> Result<(), std::io::Error> {
        let dir = data_dir.join("speech");
        std::fs::create_dir_all(&dir)?;
        let temp = dir.join(format!(".settings-{}.tmp", uuid::Uuid::new_v4()));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let result = (|| {
            let mut file = options.open(&temp)?;
            serde_json::to_writer(&mut file, self)?;
            file.flush()?;
            file.sync_all()?;
            std::fs::rename(&temp, dir.join("settings.json"))
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(temp);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_survive_reload_and_are_private() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = SpeechSettings {
            model_id: "example/model".into(),
            acceleration: SpeechAcceleration::Cpu,
        };
        settings.save(tmp.path()).unwrap();
        assert_eq!(SpeechSettings::load(tmp.path()).unwrap(), settings);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(tmp.path().join("speech/settings.json"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn service_reloads_saved_selection() {
        let tmp = tempfile::tempdir().unwrap();
        let first = super::super::SpeechService::new(tmp.path().to_owned(), "token".into());
        let settings = SpeechSettings {
            model_id: "example/model".into(),
            acceleration: SpeechAcceleration::Cpu,
        };
        first.save_settings(settings.clone()).unwrap();
        let second = super::super::SpeechService::new(tmp.path().to_owned(), "token".into());
        assert_eq!(second.settings(), settings);
    }
}
