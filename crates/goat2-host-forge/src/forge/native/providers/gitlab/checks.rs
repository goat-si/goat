//! GraphQL reads used by GitLab's detail and summary endpoints.

use super::{Call, api::GlError, mapping::ListState, model};
use serde_json::{Value, json};

const STATS: &str = "query($fullPath: ID!, $iids: [String!]) {\n  project(fullPath: $fullPath) {\n    mergeRequests(iids: $iids, first: 100) {\n      nodes { iid diffStatsSummary { additions deletions } }\n    }\n  }\n}";
const STATES: &str = "query($fullPath: ID!, $iids: [String!]) {\n  metadata { enterprise }\n  project(fullPath: $fullPath) {\n    mergeRequests(iids: $iids, first: 100) {\n      nodes { iid approved approvedBy(first: 1) { nodes { username } }\n  reviewers(first: 20) { nodes { username mergeRequestInteraction { reviewState } } }\n  headPipeline { status } }\n    }\n  }\n}";
const LABEL: &str = "query($fullPath: ID!, $iid: String!) {\n  project(fullPath: $fullPath) {\n    mergeRequest(iid: $iid) {\n      userPermissions { adminMergeRequest }\n    }\n  }\n}";

fn list_vars(call: &Call) -> Value {
    json!({"fullPath":call.key.repository,"iids":[call.key.number.to_string()]})
}
fn vars(call: &Call) -> Value {
    json!({"fullPath":call.key.repository,"iid":call.key.number.to_string()})
}

/// Optional reads may fail, but a dispatch fence or rate limit must always reach the caller.
fn recover<T>(result: Result<T, GlError>, fallback: T) -> Result<T, GlError> {
    match result {
        Ok(v) => Ok(v),
        Err(e @ (GlError::Forge(_) | GlError::RateLimited { .. } | GlError::TooLarge)) => Err(e),
        Err(_) => Ok(fallback),
    }
}

/// `gitLabPullRequestStats.ts` `listMergeRequestStats`.
pub(crate) async fn stats(call: &Call) -> Result<Option<(u64, u64)>, GlError> {
    let result = async {
        let value = call.api.graphql(STATS, list_vars(call)).await?.json()?;
        let data = value
            .get("data")
            .and_then(Value::as_object)
            .ok_or(GlError::Decode)?;
        let project = data.get("project").ok_or(GlError::Decode)?;
        if project.is_null() {
            return Ok(None);
        }
        let requests = project.get("mergeRequests").ok_or(GlError::Decode)?;
        if requests.is_null() {
            return Ok(None);
        }
        let nodes = requests
            .get("nodes")
            .and_then(Value::as_array)
            .ok_or(GlError::Decode)?;
        let mut found = None;
        for node in nodes {
            if node.is_null() {
                continue;
            }
            let iid = node
                .get("iid")
                .and_then(Value::as_str)
                .ok_or(GlError::Decode)?;
            let stats = node.get("diffStatsSummary").ok_or(GlError::Decode)?;
            if stats.is_null() {
                continue;
            }
            let adds = stats
                .get("additions")
                .and_then(Value::as_i64)
                .ok_or(GlError::Decode)?;
            let dels = stats
                .get("deletions")
                .and_then(Value::as_i64)
                .ok_or(GlError::Decode)?;
            if iid.parse::<u32>().ok() == Some(call.key.number) {
                found = Some((
                    u64::try_from(adds).map_err(|_| GlError::Decode)?,
                    u64::try_from(dels).map_err(|_| GlError::Decode)?,
                ));
            }
        }
        Ok(found)
    }
    .await;
    recover(result, None)
}

/// `gitLabListState.ts` `decodeListStatesJson`; errors in this optional read are ignored.
pub(crate) async fn list_state(call: &Call) -> Result<Option<ListState>, GlError> {
    let result = async {
        let value = call.api.graphql(STATES, list_vars(call)).await?.json()?;
        let data = value
            .get("data")
            .and_then(Value::as_object)
            .ok_or(GlError::Decode)?;
        let enterprise = data
            .get("metadata")
            .and_then(|x| x.get("enterprise"))
            .and_then(Value::as_bool);
        let nodes = data
            .get("project")
            .and_then(|x| x.get("mergeRequests"))
            .and_then(|x| x.get("nodes"))
            .and_then(Value::as_array);
        let Some(nodes) = nodes else {
            return Ok(None);
        };
        let Some(node) = nodes.iter().find(|n| {
            n.get("iid")
                .and_then(Value::as_str)
                .and_then(|s| s.parse::<u32>().ok())
                == Some(call.key.number)
        }) else {
            return Ok(None);
        };
        let approvals = node
            .get("approvedBy")
            .and_then(|x| x.get("nodes"))
            .and_then(Value::as_array)
            .map(Vec::len);
        let approved = node.get("approved").and_then(Value::as_bool);
        let changes = node
            .get("reviewers")
            .and_then(|x| x.get("nodes"))
            .and_then(Value::as_array)
            .is_some_and(|nodes| {
                nodes.iter().any(|n| {
                    n.pointer("/mergeRequestInteraction/reviewState")
                        .and_then(Value::as_str)
                        == Some("REQUESTED_CHANGES")
                })
            });
        let decision = if changes {
            Some("changes-requested")
        } else {
            match (approved, approvals) {
                (Some(false), Some(0)) if enterprise.is_none() => None,
                (Some(false), Some(count)) if enterprise == Some(true) || count > 0 => {
                    Some("review-required")
                }
                (Some(_), Some(count)) if count > 0 => Some("approved"),
                _ => None,
            }
        };
        let status = node
            .pointer("/headPipeline/status")
            .and_then(Value::as_str)
            .map(|s| model::to_pipeline_status(Some(s)));
        let checks = match status {
            Some("success") => Some("passing"),
            Some("failure" | "cancelled") => Some("failing"),
            Some("pending") => Some("pending"),
            _ => None,
        };
        Ok(Some(ListState {
            review_decision: decision.map(str::to_owned),
            checks_state: checks.map(str::to_owned),
        }))
    }
    .await;
    match result {
        Err(e @ (GlError::Forge(_) | GlError::TooLarge)) => Err(e),
        Err(_) => Ok(None),
        ok => ok,
    }
}

/// `gitLabGraphqlSupport.ts` `labelPermission`.
pub(crate) async fn label_permission(call: &Call) -> Result<bool, GlError> {
    let result = async {
        let value = call.api.graphql(LABEL, vars(call)).await?.json()?;
        let data = value
            .get("data")
            .and_then(Value::as_object)
            .ok_or(GlError::Decode)?;
        let project = data.get("project").ok_or(GlError::Decode)?;
        if project.is_null() {
            return Ok(false);
        }
        let mr = project.get("mergeRequest").ok_or(GlError::Decode)?;
        if mr.is_null() {
            return Ok(false);
        }
        mr.pointer("/userPermissions/adminMergeRequest")
            .and_then(Value::as_bool)
            .ok_or(GlError::Decode)
    }
    .await;
    recover(result, false)
}

const STAGES: &str = r#"query($fullPath: ID!, $iid: String!) {
  project(fullPath: $fullPath) {
    mergeRequest(iid: $iid) {
      headPipeline {
        path
        stages(first: 100) {
          nodes {
            name
            status
            detailedStatus { label detailsPath }
            jobs(first: 100) {
              nodes {
                name status allowFailure retried webPath detailedStatus { label }
                downstreamPipeline { status path }
              }
              pageInfo { hasNextPage }
            }
          }
          pageInfo { hasNextPage }
        }
      }
    }
  }
}"#;

/// `gitLabPipelineStages.ts` `decodePipelineStageChecksJson`.
pub(crate) async fn stages(call: &Call, url: &str) -> Result<Option<Vec<model::Check>>, GlError> {
    let origin = match url::Url::parse(url) {
        Ok(url) => url.origin().ascii_serialization(),
        Err(_) => return Ok(None),
    };
    let result = async {
        let v = call.api.graphql(STAGES, vars(call)).await?.json()?;
        if v.get("errors")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty())
        {
            return Ok(None);
        }
        let pipeline = &v["data"]["project"]["mergeRequest"]["headPipeline"];
        let stages = &pipeline["stages"];
        if stages
            .pointer("/pageInfo/hasNextPage")
            .and_then(Value::as_bool)
            == Some(true)
        {
            return Ok(None);
        }
        let Some(nodes) = stages.get("nodes").and_then(Value::as_array) else {
            return Ok(None);
        };
        if nodes
            .iter()
            .any(|s| model::trimmed(s.get("name").and_then(Value::as_str)).is_none())
        {
            return Ok(None);
        }
        let link = |path: Option<&str>| {
            model::trimmed(path)
                .filter(|p| p.starts_with('/'))
                .map(|p| format!("{origin}{p}"))
        };
        let mut checks = Vec::new();
        for stage in nodes {
            let Some(name) = model::trimmed(stage.get("name").and_then(Value::as_str)) else {
                continue;
            };
            let jobs = stage.pointer("/jobs/nodes").and_then(Value::as_array);
            let whole = jobs.is_some_and(|js| {
                !js.is_empty()
                    && js
                        .iter()
                        .all(|j| model::trimmed(j.get("name").and_then(Value::as_str)).is_some())
            }) && stage
                .pointer("/jobs/pageInfo/hasNextPage")
                .and_then(Value::as_bool)
                != Some(true);
            if !whole {
                checks.push(model::Check {
                    name,
                    status: model::to_pipeline_status(stage.get("status").and_then(Value::as_str))
                        .into(),
                    description: model::trimmed(
                        stage
                            .pointer("/detailedStatus/label")
                            .and_then(Value::as_str),
                    ),
                    url: link(
                        stage
                            .pointer("/detailedStatus/detailsPath")
                            .and_then(Value::as_str)
                            .or_else(|| pipeline.get("path").and_then(Value::as_str)),
                    ),
                    required: None,
                    placeholder: None,
                });
            } else if let Some(jobs) = jobs {
                for job in jobs {
                    if job.get("retried").and_then(Value::as_bool) == Some(true) {
                        continue;
                    }
                    let Some(job_name) = model::trimmed(job.get("name").and_then(Value::as_str))
                    else {
                        continue;
                    };
                    let downstream = job.get("downstreamPipeline").filter(|v| !v.is_null());
                    let status = model::to_pipeline_status(
                        downstream
                            .unwrap_or(job)
                            .get("status")
                            .and_then(Value::as_str),
                    );
                    checks.push(model::Check {
                        name: format!("{name} / {job_name}"),
                        status: if status == "failure"
                            && job.get("allowFailure").and_then(Value::as_bool) == Some(true)
                        {
                            "neutral"
                        } else {
                            status
                        }
                        .into(),
                        description: if downstream.is_some() {
                            Some("Downstream pipeline".into())
                        } else {
                            model::trimmed(
                                job.pointer("/detailedStatus/label").and_then(Value::as_str),
                            )
                        },
                        url: link(if let Some(d) = downstream {
                            d.get("path").and_then(Value::as_str)
                        } else {
                            job.get("webPath").and_then(Value::as_str)
                        }),
                        required: None,
                        placeholder: None,
                    });
                }
            }
        }
        Ok((!checks.is_empty()).then_some(checks))
    }
    .await;
    match result {
        Err(e @ (GlError::Forge(_) | GlError::TooLarge)) => Err(e),
        Err(_) => Ok(None),
        ok => ok,
    }
}

/// `GitLabPullRequestCli.ts` `triggerJobChecks`; bind pipeline project to the admitted repository.
pub(crate) async fn bridges(
    call: &Call,
    pipeline: model::HeadPipeline,
) -> Result<Vec<model::Check>, GlError> {
    let project = call
        .api
        .get_json(&super::reads::project(call))
        .await
        .map_err(|e| match e {
            GlError::Forge(_) => e,
            _ => GlError::Forge(crate::forge::ForgeError::Unavailable),
        })?;
    if project.get("id").and_then(Value::as_i64) != Some(pipeline.project_id) {
        return Err(GlError::Forge(crate::forge::ForgeError::Unavailable));
    }
    let result = async {
        let path = format!(
            "projects/{}/pipelines/{}/bridges?per_page=100",
            pipeline.project_id, pipeline.id
        );
        let value = call.api.get_json(&path).await?;
        let rows = value.as_array().ok_or(GlError::Decode)?;
        if rows.len() >= 100 {
            return Ok(Vec::new());
        }
        let mut checks = Vec::new();
        for job in rows {
            let Some(name) = model::trimmed(job.get("name").and_then(Value::as_str)) else {
                continue;
            };
            let Some(downstream) = job.get("downstream_pipeline").filter(|v| v.is_object()) else {
                continue;
            };
            let status =
                model::to_pipeline_status(downstream.get("status").and_then(Value::as_str));
            checks.push(model::Check {
                name,
                status: if status == "failure"
                    && job.get("allow_failure").and_then(Value::as_bool) == Some(true)
                {
                    "neutral"
                } else {
                    status
                }
                .into(),
                description: Some("Downstream pipeline".into()),
                url: model::trimmed(downstream.get("web_url").and_then(Value::as_str)),
                required: None,
                placeholder: None,
            });
        }
        Ok(checks)
    }
    .await;
    match result {
        Err(e @ (GlError::Forge(_) | GlError::TooLarge)) => Err(e),
        Err(_) => Ok(Vec::new()),
        ok => ok,
    }
}

const MAINTAINER: &str = r#"query($fullPath: ID!, $iid: String!) {
  currentUser { username }
  project(fullPath: $fullPath) {
    visibility
    mergeRequest(iid: $iid) {
      author { username }
      userPermissions { pushToSourceBranch }
      sourceBranchProtected
      sourceProject { visibility }
    }
  }
}"#;

/// `gitLabMaintainerEdits.ts` `decodeMaintainerEditsPermissionJson`.
pub(crate) async fn maintainer_permission(call: &Call) -> Result<bool, GlError> {
    let result = async {
        let v = call.api.graphql(MAINTAINER, vars(call)).await?.json()?;
        let data = v
            .get("data")
            .and_then(Value::as_object)
            .ok_or(GlError::Decode)?;
        let user = data.get("currentUser").ok_or(GlError::Decode)?;
        let project = data.get("project").ok_or(GlError::Decode)?;
        if user.is_null() || project.is_null() {
            return Ok(false);
        }
        let username = user
            .get("username")
            .and_then(Value::as_str)
            .ok_or(GlError::Decode)?;
        let mr = project.get("mergeRequest").ok_or(GlError::Decode)?;
        if mr.is_null() {
            return Ok(false);
        }
        let author = mr.get("author").ok_or(GlError::Decode)?;
        let same =
            !author.is_null() && author.get("username").and_then(Value::as_str) == Some(username);
        let push = mr
            .pointer("/userPermissions/pushToSourceBranch")
            .and_then(Value::as_bool)
            .ok_or(GlError::Decode)?;
        let protected = mr
            .get("sourceBranchProtected")
            .and_then(Value::as_bool)
            .ok_or(GlError::Decode)?;
        let visible = |v: Option<&str>| matches!(v, Some("public" | "internal"));
        Ok(same
            && push
            && !protected
            && visible(project.get("visibility").and_then(Value::as_str))
            && visible(
                mr.pointer("/sourceProject/visibility")
                    .and_then(Value::as_str),
            ))
    }
    .await;
    recover(result, false)
}
