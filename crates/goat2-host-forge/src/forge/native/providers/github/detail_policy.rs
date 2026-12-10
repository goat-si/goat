//! Required check policy, following the helper's bounded ruleset pagination.
use super::super::transport::{Ctx, Graphql};
use serde_json::{Value, json};

fn empty(state: &str) -> Value {
    json!({"state":state,"contexts":[],"checkApps":[]})
}
fn check_name(s: &str) -> bool {
    !s.is_empty() && s.trim() == s && s.len() <= 256 && !s.chars().any(char::is_control)
}
fn app_id(v: &Value) -> bool {
    v.is_null() || v.as_u64().is_some_and(|n| n > 0 && n <= u32::MAX as u64)
}

pub(crate) async fn required_policy(
    cx: &Ctx,
    repository: &str,
    number: u64,
    head: Option<&str>,
    base: &str,
) -> Value {
    let Some((owner, name)) = super::super::api::split_repository(repository) else {
        return empty("unknown");
    };
    let mut cursor: Option<String> = None;
    let mut cursors = std::collections::HashSet::new();
    let mut entries: Vec<Value> = Vec::new();
    let mut apps = Vec::new();
    for page in 0..4 {
        let mut request = Graphql::new(
            "requiredCheckContexts",
            include_str!("detail_RequiredCheckContexts.graphql"),
            "RequiredCheckContexts",
            json!({"owner":owner,"name":name,"number":number,"after":cursor}),
        );
        request.allow_reserve = true;
        let data = match cx.graphql(request).await {
            Ok(v) => v,
            Err(_) => return empty(if page == 0 { "unknown" } else { "incomplete" }),
        };
        let Some(pr) = data
            .pointer("/repository/pullRequest")
            .filter(|v| v.is_object())
        else {
            return empty(if page == 0 { "unknown" } else { "incomplete" });
        };
        let Some(reference) = pr.get("baseRef").filter(|v| v.is_object()) else {
            return empty(if page == 0 { "unknown" } else { "incomplete" });
        };
        if head.is_none()
            || pr["headRefOid"].as_str() != head
            || reference["name"].as_str() != Some(base)
        {
            return empty(if page == 0 { "unknown" } else { "incomplete" });
        }
        let Some(protection) = reference.get("branchProtectionRule") else {
            return empty(if page == 0 { "unknown" } else { "incomplete" });
        };
        let mut checks = Vec::new();
        if !protection.is_null() {
            let Some(required) = protection["requiresStatusChecks"].as_bool() else {
                return empty(if page == 0 { "unknown" } else { "incomplete" });
            };
            if required {
                let Some(list) = protection["requiredStatusChecks"].as_array() else {
                    return empty(if page == 0 { "unknown" } else { "incomplete" });
                };
                if list.len() > 100 {
                    return empty("incomplete");
                }
                for c in list {
                    let Some(id) = c.get("app") else {
                        return empty(if page == 0 { "unknown" } else { "incomplete" });
                    };
                    let id = if id.is_null() {
                        Value::Null
                    } else {
                        match id.get("databaseId") {
                            Some(v) if v.is_number() => v.clone(),
                            _ => return empty(if page == 0 { "unknown" } else { "incomplete" }),
                        }
                    };
                    checks.push((c.get("context"), id));
                }
            }
        }
        let rules = &reference["rules"];
        if protection.is_null() && rules.is_null() {
            return empty(if page == 0 { "unknown" } else { "incomplete" });
        }
        let Some(nodes) = rules["nodes"].as_array() else {
            return empty("incomplete");
        };
        let Some(next) = rules["pageInfo"]["hasNextPage"].as_bool() else {
            return empty("incomplete");
        };
        let Some(end) = rules["pageInfo"]
            .get("endCursor")
            .filter(|v| v.is_null() || v.is_string())
        else {
            return empty("incomplete");
        };
        if nodes.len() > 50 {
            return empty("incomplete");
        }
        let mut rule_count = 0;
        for rule in nodes {
            let Some(kind) = rule["type"].as_str() else {
                return empty("incomplete");
            };
            if kind != "REQUIRED_STATUS_CHECKS" {
                if !matches!(
                    kind,
                    "AUTHORIZATION"
                        | "BRANCH_NAME_PATTERN"
                        | "COMMITTER_EMAIL_PATTERN"
                        | "COMMIT_AUTHOR_EMAIL_PATTERN"
                        | "COMMIT_MESSAGE_PATTERN"
                        | "COPILOT_CODE_REVIEW"
                        | "CREATION"
                        | "DELETION"
                        | "FILE_EXTENSION_RESTRICTION"
                        | "FILE_PATH_RESTRICTION"
                        | "LICENSE_COMPLIANCE_SCANNING"
                        | "LOCK_BRANCH"
                        | "MAX_FILE_PATH_LENGTH"
                        | "MAX_FILE_SIZE"
                        | "MAX_REF_UPDATES"
                        | "MERGE_QUEUE"
                        | "MERGE_QUEUE_LOCKED_REF"
                        | "NON_FAST_FORWARD"
                        | "PULL_REQUEST"
                        | "REQUIRED_DEPLOYMENTS"
                        | "REQUIRED_LINEAR_HISTORY"
                        | "REQUIRED_REVIEW_THREAD_RESOLUTION"
                        | "REQUIRED_SIGNATURES"
                        | "SECRET_SCANNING"
                        | "TAG"
                        | "TAG_NAME_PATTERN"
                        | "UPDATE"
                        | "WORKFLOW_UPDATES"
                ) {
                    return empty("incomplete");
                }
                continue;
            }
            let params = &rule["parameters"];
            if params["__typename"] != "RequiredStatusChecksParameters" {
                return empty("incomplete");
            }
            let Some(list) = params["requiredStatusChecks"].as_array() else {
                return empty("incomplete");
            };
            rule_count += list.len();
            if rule_count > 100 {
                return empty("incomplete");
            }
            for c in list {
                let Some(id) = c
                    .get("integrationId")
                    .filter(|v| v.is_null() || v.is_number())
                else {
                    return empty(if page == 0 { "unknown" } else { "incomplete" });
                };
                checks.push((c.get("context"), id.clone()));
            }
        }
        if page == 0 {
            let Some(parsed_apps) = check_apps(pr, head) else {
                return empty("unknown");
            };
            apps = parsed_apps;
        }
        for (name, id) in checks {
            let Some(name) = name.and_then(Value::as_str).filter(|s| check_name(s)) else {
                return empty("unknown");
            };
            if !app_id(&id) {
                return empty("unknown");
            }
            let item = json!({"name":name,"appId":id});
            if !entries.contains(&item) {
                entries.push(item);
            }
            if entries.len() > 100 {
                return empty("incomplete");
            }
        }
        if !next {
            return json!({"state":"complete","contexts":entries,"checkApps":apps});
        }
        let Some(end) = end.as_str().filter(|s| !s.is_empty()) else {
            return empty("incomplete");
        };
        if !cursors.insert(end.to_owned()) {
            return empty("incomplete");
        }
        cursor = Some(end.to_owned());
    }
    empty("incomplete")
}

fn check_apps(pr: &Value, head: Option<&str>) -> Option<Vec<Value>> {
    let Some(commit) = pr
        .pointer("/commits/nodes")
        .and_then(Value::as_array)
        .and_then(|a| a.last())
        .and_then(|v| v.get("commit"))
    else {
        return Some(Vec::new());
    };
    if commit["oid"].as_str() != head {
        return Some(Vec::new());
    }
    let conn = &commit["statusCheckRollup"]["contexts"];
    let Some(nodes) = conn["nodes"].as_array() else {
        return Some(Vec::new());
    };
    if nodes.len() > 100
        || conn["pageInfo"]["hasNextPage"] != false
        || nodes
            .iter()
            .any(|n| !matches!(n["__typename"].as_str(), Some("CheckRun" | "StatusContext")))
    {
        return Some(Vec::new());
    }
    let mut all = Vec::new();
    for node in nodes {
        let is_run = node["__typename"] == "CheckRun";
        let name = node[if is_run { "name" } else { "context" }].as_str();
        let url = super::super::mapping::safe_http_url(
            &node[if is_run { "detailsUrl" } else { "targetUrl" }],
        );
        if let (Some(name), Some(url)) = (name, url) {
            all.push((
                name.to_owned(),
                url,
                node.pointer("/checkSuite/app/databaseId").cloned(),
                is_run,
            ));
        }
    }
    let mut out = Vec::new();
    for (name, url, id, is_run) in &all {
        if *is_run
            && all
                .iter()
                .filter(|(n, u, _, _)| n == name && u == url)
                .count()
                == 1
            && let Some(id) = id.as_ref().filter(|v| v.is_number())
        {
            if !check_name(name) || !app_id(id) || url.encode_utf16().count() > 4096 {
                return None;
            }
            out.push(json!({"name":name,"url":url,"appId":id}));
        }
    }
    Some(out)
}
