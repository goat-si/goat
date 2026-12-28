//! The session's skills after they changed. `skill/changed` and `plugin/changed` only say that they did, so
//! the session reads `skill/list` again and reports the whole catalog.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::ServerProviderSkill;
use goat2_engine_api::EngineEvent;
use serde_json::json;

use super::Inner;
use super::state::State;
use crate::muse::skills;

const LIST_TIMEOUT: Duration = Duration::from_secs(10);

/// One read runs at a time. A change during it asks for one more, however many there were.
#[derive(Default)]
pub(super) struct SkillRefresh {
    running: bool,
    again: bool,
}

impl Inner {
    pub(super) fn on_skills_changed(self: &Arc<Self>, state: &mut State) {
        let refresh = &mut state.skill_refresh;
        if refresh.running {
            refresh.again = true;
            return;
        }
        refresh.running = true;
        let inner = Arc::clone(self);
        tokio::spawn(async move { while inner.refresh_skills().await {} });
    }

    /// Whether another read is due.
    async fn refresh_skills(&self) -> bool {
        let skills = self.read_skills().await;
        let mut state = self.lock();
        if state.closed {
            return false;
        }
        if let Some(skills) = skills {
            self.relay.push(
                &self.events,
                EngineEvent::ProviderCatalog {
                    instance_id: self.config.provider_instance_id.clone(),
                    session_id: self.engine_ref.clone(),
                    config_epoch: self.config.provider_catalog_epoch,
                    slash_commands: skills::slash_commands(),
                    skills,
                },
            );
        }
        let refresh = &mut state.skill_refresh;
        refresh.running = std::mem::take(&mut refresh.again);
        refresh.running
    }

    /// None when Muse cannot say: the catalog the host shows stays.
    async fn read_skills(&self) -> Option<Vec<ServerProviderSkill>> {
        // A row does not say which folder it is from, so one untrusted folder leaves all of them out.
        let mut trusted = true;
        for folder in &self.config.workspace_roots {
            let trust = self.config.workspace_trust.as_ref();
            trusted = trusted && skills::is_trusted(trust, Path::new(folder)).await;
        }
        let params = json!({ "sessionId": self.engine_ref });
        let answer = self
            .client
            .request("skill/list", Some(params), LIST_TIMEOUT)
            .await
            .ok()?;
        let mut skills = skills::from_session(&answer, trusted)?;
        // A name is what the session is asked for, so one that holds a secret cannot be shown in part.
        skills.retain(|skill| self.relay.scrub_text(&skill.name) == skill.name);
        for skill in &mut skills {
            for text in [
                &mut skill.description,
                &mut skill.display_name,
                &mut skill.plugin_name,
                &mut skill.scope,
            ] {
                *text = text.take().map(|text| self.relay.scrub_text(&text));
            }
        }
        Some(skills)
    }
}
