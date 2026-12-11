//! GitHub App device-flow poll and background refresher tasks (forge lane L2). Split from
//! github_app.rs; the poll follows T3 Code GitHubAppSignIn.ts:308-376 @ 1516df5c74d
//! (Copyright (c) 2026 T3 Tools Inc., MIT, LICENSES/T3-Code-MIT.txt).

use super::*;

/// Poll GitHub for one device flow (T3 poll :308-376).
// discipline-allow: suppression-reason One device flow carries its own host, ids, code, expectation and timing.
#[allow(clippy::too_many_arguments)]
pub(super) async fn poll_flow(
    inner: Weak<Inner>,
    host: String,
    flow_id: u64,
    device_code: SecretValue,
    expected: AppExpect,
    deadline: i64,
    mut interval: i64,
    client_id: String,
) {
    loop {
        let unit = match inner.upgrade() {
            Some(inner) => inner.options.poll_unit,
            None => return,
        };
        tokio::time::sleep(unit * u32::try_from(interval).unwrap_or(60)).await;
        let Some(inner) = inner.upgrade() else {
            return;
        };
        if !inner.is_current(&host, flow_id) {
            return;
        }
        if inner.now() >= deadline {
            inner.finish(
                &host,
                flow_id,
                ForgeGithubAppOutcome::Expired,
                "The sign-in code expired. Start again.",
            );
            return;
        }
        let Some(endpoints) = inner.endpoints(&host) else {
            inner.finish(
                &host,
                flow_id,
                ForgeGithubAppOutcome::Failed,
                "GOAT cannot sign in to this host.",
            );
            return;
        };
        let Ok(url) = endpoints.web.join("login/oauth/access_token") else {
            return;
        };
        let answer: Result<TokenResponse, HttpError> = inner
            .post_form(
                url,
                &[
                    ("client_id", client_id.as_str()),
                    ("device_code", device_code.expose()),
                    ("grant_type", DEVICE_GRANT),
                ],
            )
            .await;
        // A dropped poll is retried on the next tick; the code stays valid until it expires.
        let Ok(response) = answer else {
            continue;
        };
        if response.access_token.is_some() {
            let Some(grant) = validate_grant(response, inner.now()) else {
                inner.finish(
                    &host,
                    flow_id,
                    ForgeGithubAppOutcome::Failed,
                    "GitHub returned a sign-in GOAT cannot use.",
                );
                return;
            };
            let Some(login) = inner.account_for(&endpoints, &grant.access).await else {
                inner.finish(
                    &host,
                    flow_id,
                    ForgeGithubAppOutcome::Failed,
                    "GOAT could not confirm which GitHub account signed in, so it saved nothing.",
                );
                return;
            };
            inner.commit(
                &host, flow_id, &expected, &client_id, deadline, login, grant,
            );
            // Signed in, or ended by a late answer or a changed setup: either way the flow is over.
            inner.note_change();
            return;
        }
        match response.error.as_deref() {
            Some("authorization_pending") => continue,
            Some("slow_down") => {
                interval = match response.interval {
                    Some(s) if (1..=60).contains(&s) => s,
                    _ => (interval + 5).min(60),
                };
            }
            Some("expired_token") => {
                inner.finish(
                    &host,
                    flow_id,
                    ForgeGithubAppOutcome::Expired,
                    "The sign-in code expired. Start again.",
                );
                return;
            }
            Some("access_denied") => {
                inner.finish(
                    &host,
                    flow_id,
                    ForgeGithubAppOutcome::Denied,
                    "The sign-in was cancelled on GitHub.",
                );
                return;
            }
            other => {
                let code = other
                    .filter(|c| {
                        c.len() <= 64 && c.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
                    })
                    .unwrap_or("no reason given");
                inner.finish(
                    &host,
                    flow_id,
                    ForgeGithubAppOutcome::Failed,
                    &format!("GitHub refused the sign-in ({code})."),
                );
                return;
            }
        }
    }
}

/// Keep stored App tokens fresh so the plain stored source always finds a valid one.
pub(super) async fn refresher_loop(inner: Weak<Inner>, wake: Arc<Notify>) {
    loop {
        let next_due = {
            let Some(inner) = inner.upgrade() else {
                return;
            };
            let next = inner.sweep().await;
            next.map(|due| due - inner.now())
        };
        let wait = next_due
            .map(|ms| Duration::from_millis(u64::try_from(ms.max(0)).unwrap_or(0)))
            .unwrap_or(REFRESHER_MAX)
            .clamp(REFRESHER_MIN, REFRESHER_MAX);
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            _ = wake.notified() => {}
        }
    }
}
