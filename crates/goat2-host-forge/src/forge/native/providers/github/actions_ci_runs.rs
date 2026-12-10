use super::super::super::transport::raw_failure;
use super::*;

fn ids(target: &Target<'_>, checks: &[core::Check], all: bool) -> (Vec<u64>, bool) {
    let mut found = Vec::new();
    let repo: Vec<_> = target.repo.split('/').collect();
    if repo.len() != 2 {
        return (found, false);
    }
    for check in checks {
        if !all && !matches!(check.status.as_str(), "failure" | "cancelled") {
            continue;
        }
        let Some(url) = check.url.as_deref().and_then(|u| url::Url::parse(u).ok()) else {
            continue;
        };
        let host = match url.port() {
            Some(port) => format!("{}:{port}", url.host_str().unwrap_or_default()),
            None => url.host_str().unwrap_or_default().to_owned(),
        };
        if url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || !host.eq_ignore_ascii_case(target.host)
        {
            continue;
        }
        let path: Vec<_> = url
            .path()
            .trim_end_matches('/')
            .split('/')
            .skip(1)
            .collect();
        if !(path.len() == 5 || path.len() == 7)
            || !path[0].eq_ignore_ascii_case(repo[0])
            || !path[1].eq_ignore_ascii_case(repo[1])
            || path[2] != "actions"
            || path[3] != "runs"
            || (path.len() == 7 && (path[5] != "job" || !digits(path[6])))
            || !digits(path[4])
        {
            continue;
        }
        let Some(id) = path[4]
            .parse::<u64>()
            .ok()
            .filter(|n| *n <= 9_007_199_254_740_991)
        else {
            continue;
        };
        if !found.contains(&id) {
            found.push(id);
        }
    }
    let truncated = found.len() > 50;
    found.truncate(50);
    (found, truncated)
}
fn digits(s: &str) -> bool {
    !s.is_empty() && s.len() <= 16 && !s.starts_with('0') && s.bytes().all(|b| b.is_ascii_digit())
}
fn run_valid(run: &Value, all: bool) -> bool {
    run["head_sha"].is_string()
        && run["status"].is_string()
        && run["event"].is_string()
        && (run
            .get("conclusion")
            .is_some_and(|v| v.is_null() || v.is_string()))
        && run
            .get("head_branch")
            .is_some_and(|v| v.is_null() || v.is_string())
        && run["pull_requests"].as_array().is_some_and(|prs| {
            prs.iter().all(|v| {
                v["number"]
                    .as_i64()
                    .is_some_and(|n| n.unsigned_abs() <= 9_007_199_254_740_991)
            })
        })
        && (!all
            || (run["id"]
                .as_u64()
                .is_some_and(|n| n > 0 && n <= 9_007_199_254_740_991)
                && run["repository"]["full_name"].is_string()))
}
pub(super) async fn rerun(
    cx: &Ctx,
    target: &Target<'_>,
    checks: &[core::Check],
    all: bool,
) -> Result<(), ForgeError> {
    let (ids, truncated) = ids(target, checks, all);
    if ids.is_empty() {
        return Err(ForgeError::WritePrecondition);
    }
    if !target.valid_sha(true) {
        return Err(ForgeError::Transport);
    }
    let base = format!("{}/actions/runs/", target.path()?);
    let (mut rerun, mut failed, mut skipped) = (0u8, 0u8, 0u8);
    for id in ids {
        let reply = cx
            .rest(Rest::get("readWorkflowRun", format!("{base}{id}")))
            .await;
        let run = match reply {
            Ok(reply) => reply
                .json()
                .filter(|run| (!all || !reply.invalid_utf8()) && run_valid(run, all)),
            Err(e) if !all => return Err(raw_failure(&e)),
            Err(_) => None,
        };
        let Some(run) = run else {
            if all && rerun > 0 {
                failed += 1;
                break;
            }
            return Err(ForgeError::Transport);
        };
        if (all && (run["id"].as_u64() != Some(id) || !target.repository_matches(&run)))
            || !target.belongs(&run)
            || run["head_sha"].as_str() != Some(target.sha)
            || run["status"] != "completed"
            || run["conclusion"].is_null()
            || (!all
                && !matches!(
                    run["conclusion"].as_str(),
                    Some("failure" | "timed_out" | "cancelled" | "startup_failure")
                ))
        {
            skipped += 1;
            continue;
        }
        let (operation, endpoint) = if all {
            ("rerunWorkflow", "rerun")
        } else {
            ("rerunFailedWorkflowJobs", "rerun-failed-jobs")
        };
        match cx
            .rest(Rest::new(
                operation,
                ForgeMethod::Post,
                format!("{base}{id}/{endpoint}"),
            ))
            .await
        {
            Ok(_) => {
                rerun += 1;
                if all {
                    // Kept outside this future: a whole-call deadline still reports it.
                    cx.record_accepted_run();
                }
            }
            Err(error) => {
                failed += 1;
                // rerunAllChecks: a definite refusal (403, 404, 401) moves on to the next run;
                // anything else may have been applied, so the batch stops as unknown.
                let refused = matches!(
                    error,
                    super::super::super::transport::GhError::Failed {
                        status: 403 | 404,
                        ..
                    } | super::super::super::transport::GhError::NotFound { .. }
                        | super::super::super::transport::GhError::Unauthorized
                );
                if all && !refused {
                    return Err(ForgeError::PartialRerunUnknown {
                        accepted_runs: rerun,
                    });
                }
            }
        }
    }
    if rerun == 0 && failed == 0 {
        return Err(ForgeError::WritePrecondition);
    }
    if rerun > 0 && (failed > 0 || truncated || (all && skipped > 0)) {
        return Err(if all {
            ForgeError::PartialRerunUnknown {
                accepted_runs: rerun,
            }
        } else {
            ForgeError::Transport
        });
    }
    if failed > 0 {
        return Err(ForgeError::Transport);
    }
    Ok(())
}
pub(super) async fn cancel(
    cx: &Ctx,
    target: &Target<'_>,
    input: &Map<String, Value>,
) -> Result<(), ForgeError> {
    let id = input
        .get("runId")
        .and_then(Value::as_u64)
        .filter(|id| *id > 0 && *id <= 9_007_199_254_740_991)
        .ok_or(ForgeError::WritePrecondition)?;
    if !target.valid_sha(false) {
        return Err(ForgeError::WritePrecondition);
    }
    let path = format!("{}/actions/runs/{id}", target.path()?);
    let reply = cx
        .rest(Rest::get("readWorkflowRunForCancel", &path).max_bytes(256 * 1024))
        .await
        .map_err(|e| raw_failure(&e))?;
    let valid = reply.status == 200
        && !reply.invalid_utf8()
        && reply.json().is_some_and(|run| {
            run["id"].as_u64() == Some(id)
                && run["head_sha"].as_str() == Some(target.sha)
                && target.repository_matches(&run)
                && target.belongs(&run)
                && matches!(run["status"].as_str(), Some("queued" | "in_progress"))
        });
    if !valid {
        return Err(ForgeError::WritePrecondition);
    }
    let reply = cx
        .rest(Rest::new(
            "cancelWorkflowRun",
            ForgeMethod::Post,
            format!("{path}/cancel"),
        ))
        .await
        .map_err(|e| raw_failure(&e))?;
    if reply.status != 202 {
        return Err(ForgeError::Transport);
    }
    Ok(())
}
