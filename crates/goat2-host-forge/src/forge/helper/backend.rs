//! GitLab CLI credential source and the public HelperBackend surface: construction, quota
//! diagnostics, the Forgejo token probe and the unscoped ForgeBackend reads.

use super::*;

/// Resolves glab's actual identity inside the helper before each cache/flight lookup.
pub struct GitLabCliCredentialSource {
    backend: Arc<HelperBackend>,
    cwd: PathBuf,
    origin: String,
    account: Option<String>,
}

impl GitLabCliCredentialSource {
    pub fn new(
        backend: Arc<HelperBackend>,
        cwd: PathBuf,
        origin: String,
        account: Option<String>,
    ) -> Self {
        Self {
            backend,
            cwd,
            origin,
            account,
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GitLabCliReply {
    provider: String,
    origin: String,
    account: String,
    source_fingerprint: String,
}

#[async_trait]
impl CredentialSource for GitLabCliCredentialSource {
    async fn snapshot(&self) -> Result<CredentialSnapshot, CredentialError> {
        let cwd = self
            .cwd
            .to_str()
            .filter(|s| !s.is_empty())
            .ok_or(CredentialError::Invalid)?;
        let deadline = tokio::time::Instant::now() + self.backend.inner.config.timeout;
        let result = tokio::time::timeout_at(deadline, async {
            let generation = self.backend.inner.ready(deadline).await?;
            generation
                .call(
                    "credential.gitlab_cli",
                    json!({"cwd": cwd, "origin": self.origin, "account": self.account}),
                    deadline,
                )
                .await
        })
        .await
        .map_err(|_| CredentialError::Unavailable)?
        .map_err(|_| CredentialError::Unavailable)?;
        let reply: GitLabCliReply =
            serde_json::from_value(result).map_err(|_| CredentialError::Unavailable)?;
        if reply.provider != "gitlab"
            || reply.origin != self.origin
            || self.account.as_ref().is_some_and(|a| a != &reply.account)
            || reply.account.is_empty()
            || reply.account.len() > 128
            || !reply.account.bytes().enumerate().all(|(i, b)| {
                b.is_ascii_alphanumeric() || b == b'_' || (i > 0 && (b == b'.' || b == b'-'))
            })
        {
            return Err(CredentialError::Unavailable);
        }
        CredentialSnapshot::gitlab_cli(
            CredentialMetadata {
                provider: reply.provider,
                origin: reply.origin,
                account: Some(reply.account),
                secret_kind: None,
            },
            reply.source_fingerprint,
        )
    }
}

impl HelperBackend {
    /// The account a Forgejo/Gitea token belongs to, read with that token alone through the
    /// helper's Forgejo viewer read (`forge.providers`, `GET /api/v1/user` on `origin`). Only the
    /// Forgejo adapter receives the token; its transport stays on `origin`. Used by
    /// `gitea_credentials` before it makes a snapshot. Any doubt is `Unavailable`.
    pub(crate) async fn forgejo_token_account(
        &self,
        origin: &str,
        token: &SecretValue,
    ) -> Result<String, CredentialError> {
        let host = url::Url::parse(origin)
            .ok()
            .and_then(|url| {
                let name = url.host_str()?.to_ascii_lowercase();
                Some(match url.port() {
                    Some(port) => format!("{name}:{port}"),
                    None => name,
                })
            })
            .ok_or(CredentialError::Invalid)?;
        let params = json!({"credential": {
            "provider": "forgejo",
            "origin": origin,
            "account": null,
            "sourceFingerprint": format!("gitea-verify:{}", uuid::Uuid::new_v4()),
            "value": token.expose(),
        }});
        let deadline = tokio::time::Instant::now() + self.inner.config.timeout;
        let value = tokio::time::timeout_at(deadline, async {
            let generation = self.inner.ready(deadline).await?;
            generation.call("forge.providers", params, deadline).await
        })
        .await
        .map_err(|_| CredentialError::Unavailable)?
        .map_err(|_| CredentialError::Unavailable)?;
        let providers = validate_providers(value).map_err(|_| CredentialError::Unavailable)?;
        let mut forgejo = providers.into_iter().filter(|p| p.kind == "forgejo");
        let (Some(status), None) = (forgejo.next(), forgejo.next()) else {
            return Err(CredentialError::Unavailable);
        };
        match (
            status.auth.status.as_str(),
            status.auth.host,
            status.auth.account,
        ) {
            ("authenticated", Some(reported), Some(account))
                if reported.eq_ignore_ascii_case(&host) && !account.contains(token.expose()) =>
            {
                Ok(account)
            }
            _ => Err(CredentialError::Unavailable),
        }
    }
}

impl HelperBackend {
    /// Create a helper backend; no process is started until the first read.
    pub fn new(config: HelperConfig) -> Self {
        let (changed, _) = watch::channel(0);
        Self {
            inner: Arc::new(Inner {
                config,
                machine: Mutex::new(Machine::Stopped),
                changed,
                pauses: Mutex::new(HashMap::new()),
                quota: Mutex::new(HashMap::new()),
                refusals: Mutex::new(HashMap::new()),
            }),
        }
    }

    /// Every credential's last quota report and current pauses (host diagnostics).
    pub fn quota_report(&self) -> Vec<QuotaReport> {
        let now = epoch_ms();
        let pauses = self
            .inner
            .pauses
            .lock()
            .expect("forge pauses poisoned")
            .clone();
        let quota = self
            .inner
            .quota
            .lock()
            .expect("forge quota poisoned")
            .clone();
        let refusals = self
            .inner
            .refusals
            .lock()
            .expect("forge refusals poisoned")
            .clone();
        let mut identities: Vec<CredentialIdentity> = quota.keys().cloned().collect();
        for identity in refusals.keys() {
            if !identities.contains(identity) {
                identities.push(identity.clone());
            }
        }
        for (identity, _) in pauses.keys() {
            if !identities.contains(identity) {
                identities.push(identity.clone());
            }
        }
        identities
            .into_iter()
            .map(|identity| {
                let mut active: Vec<_> = pauses
                    .iter()
                    .filter(|((key, _), until)| *key == identity && **until > now)
                    .map(|((_, mechanism), until)| (mechanism.wire(), *until))
                    .collect();
                active.sort();
                QuotaReport {
                    quota: quota.get(&identity).cloned(),
                    pauses: active,
                    refusals: refusals.get(&identity).cloned().unwrap_or_default(),
                    identity,
                }
            })
            .collect()
    }

    /// Drain and reap within the configured deadline. A timeout is reported while the
    /// background reaper continues retiring the child.
    pub async fn shutdown(&self) -> Result<(), ForgeError> {
        let deadline = tokio::time::Instant::now() + self.inner.config.timeout;
        let generation = {
            let mut machine = self
                .inner
                .machine
                .lock()
                .expect("forge supervisor poisoned");
            let generation = match &*machine {
                Machine::Starting(g) | Machine::Ready(g) | Machine::Stopping(g) => Some(g.clone()),
                Machine::Stopped => None,
            };
            if let Some(generation) = &generation {
                generation.closing.store(true, Ordering::SeqCst);
                *machine = Machine::Stopping(generation.clone());
                self.inner.notify();
            }
            generation
        };
        if let Some(generation) = generation {
            let drain = if generation.retired.load(Ordering::SeqCst) {
                Ok(())
            } else {
                tokio::time::timeout_at(deadline, generation.call("shutdown", json!({}), deadline))
                    .await
                    .map_err(|_| ForgeError::Timeout)
                    .and_then(|result| result.map(|_| ()))
            };
            generation.retire(ForgeError::Transport);
            let mut changed = self.inner.changed.subscribe();
            tokio::time::timeout_at(deadline, async {
                loop {
                    if matches!(
                        *self
                            .inner
                            .machine
                            .lock()
                            .expect("forge supervisor poisoned"),
                        Machine::Stopped
                    ) {
                        break;
                    }
                    if changed.changed().await.is_err() {
                        break;
                    }
                }
            })
            .await
            .map_err(|_| ForgeError::Timeout)?;
            drain?;
        }
        Ok(())
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        let machine = self.machine.get_mut().expect("forge supervisor poisoned");
        if let Machine::Starting(g) | Machine::Ready(g) | Machine::Stopping(g) = machine {
            g.retire(ForgeError::Transport);
        }
    }
}

#[async_trait]
impl ForgeBackend for HelperBackend {
    async fn read_pr(
        &self,
        request: &PullRequestRef,
        params: &crate::forge::PrReadParams,
    ) -> Result<ForgeRead, ForgeBackendError> {
        pr_reads::read_fake(self, request, params).await
    }
    async fn read_pull_request(
        &self,
        request: &PullRequestRef,
    ) -> Result<PullRequestSummary, ForgeBackendError> {
        let deadline = tokio::time::Instant::now() + self.inner.config.timeout;
        let operation = async {
            let generation = self.inner.ready(deadline).await?;
            let cwd = request
                .cwd
                .to_str()
                .filter(|s| !s.is_empty())
                .ok_or(ForgeError::Transport)?;
            let result = generation
                .call(
                    "pr.get",
                    json!({
                        "cwd": cwd, "host": request.host, "repository": request.repository,
                        "number": request.number.get()
                    }),
                    deadline,
                )
                .await?;
            match validate_summary(result, request) {
                Ok(summary) => Ok(summary),
                Err(error) => {
                    generation.retire(error);
                    Err(error)
                }
            }
        };
        let result = tokio::time::timeout_at(deadline, operation)
            .await
            .unwrap_or(Err(ForgeError::Timeout));
        result.map_err(|e| Box::new(e) as ForgeBackendError)
    }
}
