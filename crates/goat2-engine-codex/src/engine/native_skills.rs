//! The skills a session reports as Codex's own ([EngineSession::native_skill_snapshot]): the ones the
//! provider row shows for its workspace, read the same way.
//!
//! The session's own app-server cannot say. GOAT gives it the host's skill folders as extra roots, and
//! Codex 0.180.0 then lists those skills among its own, with Codex's own folders reordered and without
//! their scope. So a short-lived app-server without extra roots is asked, only when a message names a
//! skill (the host decides that).

use std::collections::HashSet;

use goat2_engine_api::{NativeSkill, NativeSkillSnapshot, SessionSkills};

use super::*;

pub(super) struct NativeSkills {
    options: CodexEngineOptions,
    target: Option<ProviderTarget>,
    cwd: String,
    /// What the session may load (B-14).
    limits: SessionSkills,
}

impl NativeSkills {
    pub(super) fn new(options: &CodexEngineOptions, spec: &SessionSpec) -> Self {
        Self {
            options: options.clone(),
            target: spec.instance.clone(),
            cwd: spec.engine.cwd.clone(),
            limits: spec.skills.clone(),
        }
    }

    pub(super) async fn snapshot(&self) -> Result<NativeSkillSnapshot, EngineError> {
        let target = self.target.as_ref();
        let listed = crate::probe::own_skills(&self.options, target, &self.cwd).await?;
        let limits = self.limits.clone();
        tokio::task::spawn_blocking(move || {
            let mut names = HashSet::new();
            let skills = listed.into_iter().filter(|skill| {
                let path = Path::new(&skill.path);
                skill.enabled
                    && !skill.name.starts_with(goat2_contracts::GOAT_SKILL_NAME_PREFIX)
                    && limits.allows_listed(&skill.name, path)
                    && path.is_absolute()
                    && path.is_file()
                    // Codex lists the copy that goes first in the row first.
                    && names.insert(skill.name.clone())
            });
            let skills = skills.map(|skill| NativeSkill {
                name: skill.name,
                path: skill.path.into(),
                user_invocation_only: skill.user_invocation_only == Some(true),
            });
            NativeSkillSnapshot(skills.collect())
        })
        .await
        .map_err(|_| EngineError::Unavailable("Codex skill discovery failed".into()))
    }
}
