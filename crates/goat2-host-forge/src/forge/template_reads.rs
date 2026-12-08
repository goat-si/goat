//! PR-template reads on the resolved or verified base remote.
use std::path::Path;

use super::{ForgeHost, ForgeHostError};

impl ForgeHost {
    /// Discover committed GitHub PR templates for a selected or automatically resolved base.
    pub async fn git_pr_templates(
        &self,
        cwd: &Path,
        base: Option<&str>,
    ) -> Result<Vec<[String; 2]>, ForgeHostError> {
        Ok(super::super::git_actions::read_pr_template_choices(&self.git, cwd, base).await?)
    }

    /// Read templates from a remote already resolved from verified fork-parent metadata.
    pub async fn git_pr_templates_from_remote(
        &self,
        cwd: &Path,
        base: Option<&str>,
        remote: &str,
    ) -> Result<Vec<[String; 2]>, ForgeHostError> {
        Ok(
            super::super::git_actions::read_pr_template_choices_with_remote(
                &self.git,
                cwd,
                base,
                Some(remote),
            )
            .await?,
        )
    }
}
