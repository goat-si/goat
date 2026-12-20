//! Persistent speech model and non-secret Live Voice provider selection.
//! API keys are NEVER stored in this file; they live exclusively in `ManagedSecretsVault`.
use goat2_contracts::LiveVoiceSettings;
use serde::{Deserialize, Serialize};
use std::{io::Write, path::Path};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeechSettings {
    pub model_id: String,
    pub acceleration: SpeechAcceleration,
    #[serde(default)]
    pub live_voice: LiveVoiceSettings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SpeechAcceleration {
    Auto,
    Cpu,
}

impl From<SpeechAcceleration> for super::AccelerationPreference {
    fn from(acceleration: SpeechAcceleration) -> Self {
        match acceleration {
            SpeechAcceleration::Auto => Self::Auto,
            SpeechAcceleration::Cpu => Self::Cpu,
        }
    }
}

impl Default for SpeechSettings {
    fn default() -> Self {
        Self {
            model_id: super::catalog::DEFAULT_MODEL_ID.to_owned(),
            acceleration: SpeechAcceleration::Auto,
            live_voice: LiveVoiceSettings::default(),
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
            live_voice: LiveVoiceSettings::default(),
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
            live_voice: LiveVoiceSettings::default(),
        };
        first.save_settings(settings.clone()).unwrap();
        let second = super::super::SpeechService::new(tmp.path().to_owned(), "token".into());
        assert_eq!(second.settings(), settings);
    }

    /// A service as the host builds it, with no speech environment variables or bundled engine.
    fn service_without_env(data_dir: &Path) -> std::sync::Arc<super::super::SpeechService> {
        super::super::SpeechService::new_with_env(
            data_dir.to_owned(),
            "token".into(),
            None,
            None,
            None,
            None,
        )
    }

    fn reported_preference(
        service: &super::super::SpeechService,
    ) -> super::super::AccelerationPreference {
        service.capability_status().accelerator.preference
    }

    #[test]
    fn status_reports_the_saved_acceleration_preference_at_start() {
        use super::super::AccelerationPreference;
        let tmp = tempfile::tempdir().unwrap();
        // Nothing saved yet: the default setting is Auto, and status must say so.
        assert_eq!(
            SpeechSettings::default().acceleration,
            SpeechAcceleration::Auto
        );
        assert_eq!(
            reported_preference(&service_without_env(tmp.path())),
            AccelerationPreference::Auto
        );

        let cpu = tempfile::tempdir().unwrap();
        SpeechSettings {
            model_id: "example/model".into(),
            acceleration: SpeechAcceleration::Cpu,
            live_voice: LiveVoiceSettings::default(),
        }
        .save(cpu.path())
        .unwrap();
        assert_eq!(
            reported_preference(&service_without_env(cpu.path())),
            AccelerationPreference::Cpu
        );
    }

    #[test]
    fn saving_a_new_acceleration_applies_it_to_the_running_service() {
        use super::super::AccelerationPreference;
        let tmp = tempfile::tempdir().unwrap();
        let service = service_without_env(tmp.path());
        let mut settings = service.settings();
        settings.acceleration = SpeechAcceleration::Cpu;
        service.save_settings(settings.clone()).unwrap();
        assert_eq!(reported_preference(&service), AccelerationPreference::Cpu);

        settings.acceleration = SpeechAcceleration::Auto;
        service.save_settings(settings).unwrap();
        assert_eq!(reported_preference(&service), AccelerationPreference::Auto);
    }

    #[test]
    fn saving_only_a_new_model_keeps_the_fallback_history() {
        let tmp = tempfile::tempdir().unwrap();
        let service = service_without_env(tmp.path());
        service
            .fallback()
            .record_crash(super::super::CrashKind::ProcessCrash { exit_code: Some(1) });
        let before = service.capability_status().accelerator;
        assert_eq!(before.recent_crash_count, 1);

        let mut settings = service.settings();
        settings.model_id = "example/other-model".into();
        service.save_settings(settings).unwrap();

        assert_eq!(service.capability_status().accelerator, before);
    }
}
