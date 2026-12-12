//! The hardening profile a [`super::Git`] runner can carry (carry pack handoff).

/// A fixed profile for a runner that must not run anything a repository configures: `-c`
/// settings put before every command's own arguments, variables removed from git's environment,
/// and variables set after the caller's own (`GitOptions::env`), so a call site cannot undo them.
#[derive(Default)]
pub struct GitHardening {
    pub config_args: Vec<String>,
    pub env_remove: Vec<&'static str>,
    pub env: Vec<(String, String)>,
    /// Kept for as long as a runner with this profile exists (an empty hooks folder on Windows).
    pub keep: Option<Box<dyn std::any::Any + Send + Sync>>,
}

impl std::fmt::Debug for GitHardening {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitHardening")
            .field("config_args", &self.config_args)
            .field("env_remove", &self.env_remove)
            .field(
                "env_keys",
                &self.env.iter().map(|(k, _)| k).collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}
