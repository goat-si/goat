//! Cancellable `git push` entrypoint with non-interactive environment defaults and clean
//! process-group teardown on [`CancellationToken`] cancellation.

use std::path::Path;
use std::time::Duration;

use super::{
    CancellationToken, Git, GitCommandError, GitFailureReason, GitOptions, GitOutput,
    NON_INTERACTIVE_ENV,
};

/// Default total timeout for a `git push` invocation.
pub const GIT_PUSH_TIMEOUT: Duration = Duration::from_secs(180);

/// Parameters for [`Git::push_cancellable`].
#[derive(Debug, Clone)]
pub struct GitPushRequest<'a> {
    pub remote: &'a str,
    pub refspec: &'a str,
    pub set_upstream: bool,
    pub extra_env: Vec<(String, String)>,
    pub timeout: Option<Duration>,
}

impl<'a> GitPushRequest<'a> {
    pub fn new(remote: &'a str, refspec: &'a str) -> Self {
        Self {
            remote,
            refspec,
            set_upstream: false,
            extra_env: Vec::new(),
            timeout: Some(GIT_PUSH_TIMEOUT),
        }
    }
}

impl Git {
    /// Runs `git push` wired to a cooperative [`CancellationToken`].
    ///
    /// If `cancel` is triggered before or during execution, the child process and its entire
    /// process group (e.g. hung `ssh`, credential helpers, or `pre-push` hooks) are terminated and
    /// reaped promptly and [`GitFailureReason::Cancelled`] is returned.
    pub async fn push_cancellable(
        &self,
        cwd: &Path,
        request: GitPushRequest<'_>,
        cancel: CancellationToken,
    ) -> Result<GitOutput, GitCommandError> {
        if request.remote.trim().is_empty() || request.remote.starts_with('-') {
            return Err(GitCommandError::new(
                "git.push",
                cwd,
                GitFailureReason::InvalidInput,
                "Invalid push remote name.",
            ));
        }
        if request.refspec.trim().is_empty() || request.refspec.starts_with('-') {
            return Err(GitCommandError::new(
                "git.push",
                cwd,
                GitFailureReason::InvalidInput,
                "Invalid push refspec.",
            ));
        }
        let mut args: Vec<&str> = Vec::with_capacity(5);
        args.push("push");
        if request.set_upstream {
            args.push("--set-upstream");
        }
        args.push("--");
        args.push(request.remote);
        args.push(request.refspec);

        let mut env: Vec<(String, String)> = NON_INTERACTIVE_ENV
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        env.extend(request.extra_env);

        self.run(
            "git.push",
            cwd,
            &args,
            GitOptions {
                env,
                timeout: request.timeout.or(Some(GIT_PUSH_TIMEOUT)),
                cancel: Some(cancel),
                ..Default::default()
            },
        )
        .await
    }
}
