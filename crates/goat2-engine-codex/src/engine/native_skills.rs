//! Query a separate app-server without extra roots when a message names a skill. The session's own
//! listing mixes host and native roots and loses their scope.

use std::collections::HashSet;

use goat2_engine_api::{NativeSkill, NativeSkillSnapshot, SessionSkills};

use super::*;

pub(super) struct NativeSkills {
    options: CodexEngineOptions,
    target: Option<ProviderTarget>,
    cwd: String,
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
