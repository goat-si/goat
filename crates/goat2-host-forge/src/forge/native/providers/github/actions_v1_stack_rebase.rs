//! Stack update, ported from githubStackActions.ts and githubStackRebase.ts.
use super::super::super::super::{
    api,
    git_process::CredentialedGit,
    transport::{Ctx, GhError, Graphql, Rest},
};
use crate::forge::ForgeError;
use serde_json::{Map, Value, json};

/// v1 answers every stack failure as a transport error; a changed credential keeps its own error.
fn failure(error: GhError) -> ForgeError {
    error.fence().unwrap_or(ForgeError::Transport)
}

#[cfg(test)]
#[path = "actions_v1_stack_rebase_tests.rs"]
mod tests;

#[cfg(test)]
#[derive(Default)]
pub(super) struct GitRemoteOverride(pub std::sync::Mutex<Option<String>>);

struct Layer<'a> {
    number: u64,
    branch: &'a str,
    sha: Option<&'a str>,
    state: &'static str,
}

fn valid_sha(sha: &str) -> bool {
    matches!(sha.len(), 40 | 64) && sha.bytes().all(|b| b.is_ascii_hexdigit())
}

fn valid_ref(name: &str) -> bool {
    !name.is_empty()
        && name != "@"
        && !name.starts_with(['-', '/', '.'])
        && !name.ends_with(['/', '.'])
        && !name.contains("..")
        && !name.contains("@{")
        && !name.contains("//")
        && !name.chars().any(|c| {
            c.is_whitespace()
                || c.is_control()
                || matches!(c, ':' | '~' | '^' | '?' | '*' | '[' | '\\')
        })
        && name
            .split('/')
            .all(|part| !part.starts_with('.') && !part.ends_with(".lock"))
}

fn parse_layer(value: &Value) -> Result<Layer<'_>, ForgeError> {
    let number = value
        .get("number")
        .and_then(Value::as_u64)
        .ok_or(ForgeError::Transport)?;
    let head = value
        .get("head")
        .and_then(Value::as_object)
        .ok_or(ForgeError::Transport)?;
    let branch = head
        .get("ref")
        .and_then(Value::as_str)
        .ok_or(ForgeError::Transport)?;
    let sha = match head.get("sha") {
        None => None,
        Some(v) => Some(v.as_str().ok_or(ForgeError::Transport)?),
    };
    if !valid_ref(branch) || sha.is_some_and(|sha| !valid_sha(sha)) {
        return Err(ForgeError::Transport);
    }
    let state = match value.get("state") {
        None | Some(Value::Null) => "",
        Some(v) => v.as_str().ok_or(ForgeError::Transport)?,
    };
    let merged = match value.get("merged_at") {
        None | Some(Value::Null) => false,
        Some(v) => !v.as_str().ok_or(ForgeError::Transport)?.trim().is_empty(),
    };
    for field in ["title", "draft"] {
        if let Some(v) = value.get(field)
            && ((field == "title" && !v.is_string()) || (field == "draft" && !v.is_boolean()))
        {
            return Err(ForgeError::Transport);
        }
    }
    let state = if merged || state.trim().eq_ignore_ascii_case("merged") {
        "merged"
    } else if state.trim().eq_ignore_ascii_case("closed") {
        "closed"
    } else {
        "open"
    };
    Ok(Layer {
        number,
        branch,
        sha,
        state,
    })
}

pub(super) async fn run(
    cx: &Ctx,
    params: &Value,
    input: &Map<String, Value>,
) -> Result<Value, ForgeError> {
    let repository = params
        .get("repository")
        .and_then(Value::as_str)
        .ok_or(ForgeError::Transport)?;
    let (owner, name) = api::split_repository(repository).ok_or(ForgeError::Transport)?;
    let route = api::repo_route(repository).ok_or(ForgeError::Transport)?;
    let number = params
        .get("number")
        .and_then(Value::as_u64)
        .ok_or(ForgeError::Transport)?;
    let response = cx
        .rest(Rest::get(
            "runGitHubStackAction",
            format!("{route}/stacks?pull_request={number}"),
        ))
        .await
        .map_err(failure)?;
    let body = response.json().ok_or(ForgeError::Transport)?;
    let stacks = body.as_array().ok_or(ForgeError::Transport)?;
    // Decode every element before selecting the first, just as Schema.Array does.
    for stack in stacks {
        if stack.get("number").and_then(Value::as_i64).is_none()
            || stack.get("url").and_then(Value::as_str).is_none()
            || stack
                .get("base")
                .and_then(|v| v.as_str().or_else(|| v.get("ref").and_then(Value::as_str)))
                .is_none()
        {
            return Err(ForgeError::Transport);
        }
        let stack_base = stack
            .get("base")
            .and_then(|v| v.as_str().or_else(|| v.get("ref").and_then(Value::as_str)))
            .ok_or(ForgeError::Transport)?;
        if !valid_ref(stack_base) {
            return Err(ForgeError::Transport);
        }
        for field in ["node_id", "html_url"] {
            if stack
                .get(field)
                .is_some_and(|v| !v.is_null() && !v.is_string())
            {
                return Err(ForgeError::Transport);
            }
        }
        if stack
            .get("id")
            .is_some_and(|v| !v.is_null() && !v.is_string() && v.as_i64().is_none())
        {
            return Err(ForgeError::Transport);
        }
        for layer in stack
            .get("pull_requests")
            .and_then(Value::as_array)
            .ok_or(ForgeError::Transport)?
        {
            parse_layer(layer)?;
        }
    }
    let stack = stacks.first().ok_or(ForgeError::Transport)?;
    if stack.get("number") != input.get("stackNumber") {
        return Err(ForgeError::Transport);
    }
    let base_value = &stack["base"];
    let base = base_value
        .as_str()
        .or_else(|| base_value.get("ref").and_then(Value::as_str))
        .ok_or(ForgeError::Transport)?;
    let layers = stack["pull_requests"]
        .as_array()
        .ok_or(ForgeError::Transport)?
        .iter()
        .map(parse_layer)
        .collect::<Result<Vec<_>, _>>()?;
    if layers.iter().position(|layer| layer.number == number) != layers.len().checked_sub(1) {
        return Err(ForgeError::Transport);
    }
    let open: Vec<_> = layers
        .iter()
        .filter(|layer| layer.state != "merged")
        .collect();
    let expected = input
        .get("expectedStackHeads")
        .and_then(Value::as_array)
        .ok_or(ForgeError::Transport)?;
    if expected.iter().any(|entry| {
        !entry
            .get("headSha")
            .and_then(Value::as_str)
            .is_some_and(valid_sha)
    }) {
        return Err(ForgeError::Transport);
    }
    if open.is_empty()
        || open.len() != expected.len()
        || open.iter().any(|layer| {
            layer.state != "open"
                || layer.sha.is_none_or(str::is_empty)
                || expected
                    .iter()
                    .filter(|e| {
                        e.get("number").and_then(Value::as_u64) == Some(layer.number)
                            && e.get("headSha").and_then(Value::as_str) == layer.sha
                    })
                    .count()
                    != 1
        })
    {
        return Err(ForgeError::Transport);
    }
    let mut variables = Map::new();
    let mut definitions = String::new();
    let mut selections = String::new();
    for (index, layer) in open.iter().enumerate() {
        definitions.push_str(&format!(
            "$_{index}_owner:String!$_{index}_name:String!$_{index}_number:Int!"
        ));
        selections.push_str(&format!("_{index}_repository:repository(owner:$_{index}_owner name:$_{index}_name){{pullRequest(number:$_{index}_number){{headRepository{{viewerPermission}}maintainerCanModify}}}}"));
        variables.insert(format!("_{index}_owner"), json!(owner));
        variables.insert(format!("_{index}_name"), json!(name));
        variables.insert(format!("_{index}_number"), json!(layer.number));
    }
    let doc = format!(
        "query PullRequestBranchAccess({definitions}){{goatRateLimit:rateLimit{{cost}} {selections}}}"
    );
    let mut query = Graphql::new(
        "runGitHubStackAction",
        "",
        "PullRequestBranchAccess",
        Value::Object(variables),
    );
    query.document = doc.into();
    query.allow_reserve = true;
    let access = cx.graphql(query).await.map_err(failure)?;
    for index in 0..open.len() {
        let pr = access
            .get(format!("_{index}_repository"))
            .and_then(|r| r.get("pullRequest"))
            .filter(|p| p.is_object())
            .ok_or(ForgeError::Transport)?;
        let modify = pr
            .get("maintainerCanModify")
            .and_then(Value::as_bool)
            .ok_or(ForgeError::Transport)?;
        let head = pr
            .get("headRepository")
            .filter(|h| h.is_object())
            .ok_or(ForgeError::Transport)?;
        let permission = head.get("viewerPermission").ok_or(ForgeError::Transport)?;
        if !permission.is_null()
            && !matches!(
                permission.as_str(),
                Some("ADMIN" | "MAINTAIN" | "WRITE" | "TRIAGE" | "READ")
            )
        {
            return Err(ForgeError::Transport);
        }
        let writable = permission.is_null()
            || matches!(permission.as_str(), Some("ADMIN" | "MAINTAIN" | "WRITE"));
        if !modify && !writable {
            return Err(ForgeError::Transport);
        }
    }
    let first_index = layers
        .iter()
        .position(|layer| layer.number == open[0].number)
        .ok_or(ForgeError::Transport)?;
    let merged = first_index.checked_sub(1).and_then(|i| layers[i].sha);
    let remote = CredentialedGit::remote_url(&cx.host, repository);
    #[cfg(test)]
    let remote = cx
        .shared
        .extension::<GitRemoteOverride>()
        .0
        .lock()
        .map_err(|_| ForgeError::Transport)?
        .clone()
        .unwrap_or(remote);
    cascade(cx, &remote, base, &open, merged).await?;
    Ok(json!({}))
}

async fn cascade(
    cx: &Ctx,
    remote: &str,
    base: &str,
    layers: &[&Layer<'_>],
    merged: Option<&str>,
) -> Result<(), ForgeError> {
    if !valid_ref(base)
        || merged.is_some_and(|sha| !valid_sha(sha))
        || layers
            .iter()
            .any(|layer| !valid_ref(layer.branch) || layer.sha.is_none_or(|sha| !valid_sha(sha)))
    {
        return Err(ForgeError::Transport);
    }
    let git = cx.credentialed_git(remote).await.map_err(failure)?;
    let run = |args: Vec<String>, allow| {
        let git = &git;
        async move {
            git.run(&args.iter().map(String::as_str).collect::<Vec<_>>(), allow)
                .await
                .map_err(failure)
        }
    };
    run(vec!["init".into(), "--quiet".into()], false).await?;
    run(
        vec![
            "remote".into(),
            "add".into(),
            "origin".into(),
            git.remote().into(),
        ],
        false,
    )
    .await?;
    let mut fetch = vec![
        "fetch".into(),
        "--quiet".into(),
        "--no-tags".into(),
        "--".into(),
        "origin".into(),
        format!("+refs/heads/{base}:refs/remotes/origin/{base}"),
    ];
    fetch.extend(layers.iter().map(|layer| {
        format!(
            "+refs/heads/{}:refs/remotes/origin/{}",
            layer.branch, layer.branch
        )
    }));
    run(fetch, false).await?;
    let first = layers
        .first()
        .ok_or(ForgeError::Transport)?
        .sha
        .ok_or(ForgeError::Transport)?;
    let merged_parent = if let Some(sha) = merged {
        (run(
            vec![
                "merge-base".into(),
                "--is-ancestor".into(),
                "--".into(),
                sha.into(),
                first.into(),
            ],
            true,
        )
        .await?
        .exit_code
            == 0)
            .then_some(sha)
    } else {
        None
    };
    let mut parent_old = format!("origin/{base}");
    let mut parent_new = parent_old.clone();
    for (index, layer) in layers.iter().enumerate() {
        let sha = layer.sha.ok_or(ForgeError::Transport)?;
        let upstream = if index == 0 {
            if let Some(sha) = merged_parent {
                sha.to_owned()
            } else {
                run(
                    vec![
                        "merge-base".into(),
                        "--".into(),
                        parent_old.clone(),
                        sha.into(),
                    ],
                    false,
                )
                .await?
                .stdout
                .trim()
                .to_owned()
            }
        } else {
            parent_old.clone()
        };
        if index == 0 && merged_parent.is_none() && !valid_sha(&upstream) {
            return Err(ForgeError::Transport);
        }
        run(
            vec![
                "checkout".into(),
                "--quiet".into(),
                "--detach".into(),
                sha.into(),
                "--".into(),
            ],
            false,
        )
        .await?;
        let result = run(
            vec![
                "rebase".into(),
                "--quiet".into(),
                "--onto".into(),
                parent_new.clone(),
                "--".into(),
                upstream,
            ],
            true,
        )
        .await?;
        if result.exit_code != 0 {
            let _ = run(vec!["rebase".into(), "--abort".into()], true).await;
            return Err(ForgeError::Transport);
        }
        let rebased = run(vec!["rev-parse".into(), "HEAD".into()], false)
            .await?
            .stdout
            .trim()
            .to_owned();
        if !valid_sha(&rebased) {
            return Err(ForgeError::Transport);
        }
        if rebased != sha {
            run(
                vec![
                    "push".into(),
                    "--quiet".into(),
                    format!("--force-with-lease=refs/heads/{}:{sha}", layer.branch),
                    "--".into(),
                    "origin".into(),
                    format!("{rebased}:refs/heads/{}", layer.branch),
                ],
                false,
            )
            .await?;
        }
        parent_old = sha.to_owned();
        parent_new = rebased;
    }
    Ok(())
}
