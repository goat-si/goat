//! URL/deep-link parsing and canonical path generation for [`super::push_normalizer`].

use std::collections::BTreeMap;

use url::Url;

use crate::links::{APP_SCHEMES, DeepLinkTarget, parse_deep_link, read_app_link};

use super::NotificationError;
use super::push_normalizer::CanonicalPushRoute;
use super::router::{canonicalize_id, has_residual_path_escape};

const MAX_PUSH_URL_BYTES: usize = 2048;

pub(super) fn parse_push_url_route(
    raw_url: &str,
    fallback_env: Option<&str>,
    machine_id: Option<&str>,
) -> Result<CanonicalPushRoute, NotificationError> {
    let trimmed = raw_url.trim();
    if trimmed.len() > MAX_PUSH_URL_BYTES {
        return Err(NotificationError::InvalidPayload {
            reason: "push deep link URL is too long".into(),
        });
    }
    // Schemes of other builds mean the same pages. Which of them this app takes is its own check.
    let canonical_for_core = if trimmed.starts_with('/') && !trimmed.starts_with("//") {
        format!("goat2:/{trimmed}")
    } else if let Some((scheme, rest)) = trimmed.split_once("://")
        && APP_SCHEMES.contains(&scheme.to_ascii_lowercase().as_str())
    {
        format!("goat2://{rest}")
    } else {
        trimmed.to_owned()
    };
    let link =
        read_app_link(&canonical_for_core).map_err(|_| NotificationError::InvalidPayload {
            reason: "push deep link URL blocked by security policy".into(),
        })?;

    if acts_on_the_app(&link.path) {
        return Err(NotificationError::InvalidPayload {
            reason: "push deep link opens a page that needs the person".into(),
        });
    }

    let url = Url::parse(&canonical_for_core).map_err(|_| NotificationError::InvalidPayload {
        reason: "malformed push deep link URL".into(),
    })?;
    let query: BTreeMap<String, String> = url
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    let q_id = |keys: &[&str]| -> Result<Option<String>, NotificationError> {
        for k in keys {
            if let Some(v) = query.get(*k)
                && !v.trim().is_empty()
            {
                return Ok(Some(canonicalize_id(k, v)?));
            }
        }
        Ok(None)
    };

    if let Ok(parsed) = parse_deep_link(&canonical_for_core) {
        return route_from_deep_link_target(parsed.target, &q_id, fallback_env, machine_id);
    }

    let page = CanonicalPushRoute::Page {
        address: link.address,
    };
    let host = url
        .host_str()
        .filter(|host| url.scheme() != "https" && !host.is_empty());
    let path = url.path_segments().into_iter().flatten();
    // A repository or a file name may hold what no id does. Such a page is the app's to open.
    let Ok(segments) = host
        .into_iter()
        .chain(path.filter(|segment| !segment.is_empty()))
        .map(decode_push_segment)
        .collect::<Result<Vec<String>, _>>()
    else {
        return Ok(page);
    };
    let head = segments
        .first()
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let rest = if segments.len() > 1 {
        &segments[1..]
    } else {
        &[]
    };
    let env_or = |explicit: Option<String>| explicit.or_else(|| fallback_env.map(str::to_owned));
    let mach = machine_id.map(str::to_owned);

    match head.as_str() {
        "thread" | "threads" if rest.len() == 1 => Ok(CanonicalPushRoute::Thread {
            environment_id: env_or(q_id(&["machine", "env", "environmentId"])?),
            machine_id: mach,
            thread_id: canonicalize_id("thread_id", &rest[0])?,
            message_id: q_id(&["message", "messageId"])?,
        }),
        "bot" | "bots" if rest.len() == 1 => Ok(CanonicalPushRoute::Bot {
            environment_id: env_or(q_id(&["rosterEnvironmentId", "env", "environmentId"])?),
            machine_id: mach,
            bot_id: Some(canonicalize_id("bot_id", &rest[0])?),
            thread_id: q_id(&["threadId", "task"])?,
        }),
        "decision" | "decisions" | "approval" | "approvals" if rest.len() <= 2 => {
            let (env, dec, req) = match rest.len() {
                0 => (
                    env_or(q_id(&["env", "environmentId"])?),
                    q_id(&["decisionId", "id"])?,
                    q_id(&["requestId", "request_id"])?,
                ),
                1 => (
                    env_or(q_id(&["env", "environmentId"])?),
                    Some(canonicalize_id("decision_id", &rest[0])?),
                    q_id(&["requestId", "request_id"])?,
                ),
                _ => (
                    Some(canonicalize_id("environment_id", &rest[0])?),
                    None,
                    Some(canonicalize_id("request_id", &rest[1])?),
                ),
            };
            Ok(CanonicalPushRoute::Decision {
                environment_id: env,
                machine_id: mach,
                decision_id: dec,
                request_id: req,
                thread_id: q_id(&["thread", "threadId"])?,
            })
        }
        "handoff" | "handoffs" if rest.len() <= 2 => {
            let (env, id) = match rest.len() {
                0 => (
                    env_or(q_id(&["env", "environmentId"])?),
                    q_id(&["handoffId", "id"])?,
                ),
                1 => (
                    env_or(q_id(&["env", "environmentId"])?),
                    Some(canonicalize_id("handoff_id", &rest[0])?),
                ),
                _ => (
                    Some(canonicalize_id("environment_id", &rest[0])?),
                    Some(canonicalize_id("handoff_id", &rest[1])?),
                ),
            };
            Ok(CanonicalPushRoute::Handoff {
                environment_id: env,
                machine_id: mach,
                handoff_id: id,
                thread_id: q_id(&["thread", "threadId"])?,
            })
        }
        "artifact" | "artifacts" if rest.len() <= 2 => {
            let (env, artifact_id) = match rest.len() {
                0 => {
                    let id = q_id(&["artifactId", "id"])?.ok_or_else(|| {
                        NotificationError::InvalidPayload {
                            reason: "artifact deep link requires artifactId".into(),
                        }
                    })?;
                    (env_or(q_id(&["env", "environmentId"])?), id)
                }
                1 => (
                    env_or(q_id(&["env", "environmentId"])?),
                    canonicalize_id("artifact_id", &rest[0])?,
                ),
                _ => (
                    Some(canonicalize_id("environment_id", &rest[0])?),
                    canonicalize_id("artifact_id", &rest[1])?,
                ),
            };
            Ok(CanonicalPushRoute::Artifact {
                environment_id: env,
                machine_id: mach,
                artifact_id,
                thread_id: q_id(&["thread", "threadId"])?,
            })
        }
        "pr" | "prs" | "pull-requests" if rest.len() == 2 => Ok(CanonicalPushRoute::PullRequest {
            environment_id: Some(canonicalize_id("environment_id", &rest[0])?),
            machine_id: mach,
            repository: query
                .get("repo")
                .map(|r| validate_repo_slug(r))
                .transpose()?,
            number: Some(parse_positive_u64(&rest[1])?),
            host: q_id(&["host"])?,
            thread_id: q_id(&["thread", "threadId"])?,
        }),
        _ => Ok(page),
    }
}

/// Pages that prepare a Git action, add a computer or delete the account. A person goes there, a push does not lead there.
fn acts_on_the_app(path: &[String]) -> bool {
    let is = |index: usize, name: &str| {
        path.get(index)
            .is_some_and(|segment| segment.eq_ignore_ascii_case(name))
    };
    is(path.len() - 1, "git-confirm")
        || (is(0, "connections") && is(1, "new"))
        || (is(0, "settings")
            && (is(1, "environment-new") || (is(1, "account") && is(2, "delete"))))
}

fn route_from_deep_link_target(
    target: DeepLinkTarget,
    q_id: &impl Fn(&[&str]) -> Result<Option<String>, NotificationError>,
    fallback_env: Option<&str>,
    machine_id: Option<&str>,
) -> Result<CanonicalPushRoute, NotificationError> {
    let mach = machine_id.map(str::to_owned);
    Ok(match target {
        DeepLinkTarget::Thread {
            environment_id,
            thread_id,
            message_id,
        } => CanonicalPushRoute::Thread {
            environment_id: Some(canonicalize_id("environment_id", &environment_id)?),
            machine_id: mach,
            thread_id: canonicalize_id("thread_id", &thread_id)?,
            message_id: message_id
                .as_deref()
                .map(|m| canonicalize_id("message_id", m))
                .transpose()?,
        },
        DeepLinkTarget::Bot {
            environment_id,
            bot_id,
            task_id,
        } => CanonicalPushRoute::Bot {
            environment_id: environment_id
                .as_deref()
                .map(|e| canonicalize_id("environment_id", e))
                .transpose()?
                .or(q_id(&["rosterEnvironmentId", "environmentId"])?)
                .or_else(|| fallback_env.map(str::to_owned)),
            machine_id: mach,
            bot_id: bot_id
                .as_deref()
                .map(|b| canonicalize_id("bot_id", b))
                .transpose()?
                .or(q_id(&["botId", "bot_id"])?),
            thread_id: task_id
                .as_deref()
                .map(|t| canonicalize_id("thread_id", t))
                .transpose()?
                .or(q_id(&["threadId", "thread_id"])?),
        },
        DeepLinkTarget::Inbox {
            environment_id,
            filter,
        } => {
            let safe_env = environment_id
                .as_deref()
                .map(|e| canonicalize_id("environment_id", e))
                .transpose()?
                .or(q_id(&["environmentId"])?)
                .or_else(|| fallback_env.map(str::to_owned));
            let safe_filter = filter
                .as_deref()
                .map(|f| canonicalize_id("filter", f))
                .transpose()?;
            if safe_filter.as_deref() == Some("approvals")
                && q_id(&["decisionId", "requestId", "request_id"])?.is_some()
            {
                CanonicalPushRoute::Decision {
                    environment_id: safe_env,
                    machine_id: mach,
                    decision_id: q_id(&["decisionId", "id"])?,
                    request_id: q_id(&["requestId", "request_id"])?,
                    thread_id: q_id(&["thread", "threadId"])?,
                }
            } else {
                CanonicalPushRoute::Inbox {
                    environment_id: safe_env,
                    machine_id: mach,
                    filter: safe_filter,
                }
            }
        }
        DeepLinkTarget::Pairing {
            invite_code,
            relay_hint,
        } => CanonicalPushRoute::Pairing {
            invite_code,
            relay_hint,
        },
        DeepLinkTarget::Approval {
            environment_id,
            request_id,
            thread_id,
        } => CanonicalPushRoute::Decision {
            environment_id: Some(canonicalize_id("environment_id", &environment_id)?),
            machine_id: mach,
            decision_id: None,
            request_id: Some(canonicalize_id("request_id", &request_id)?),
            thread_id: thread_id
                .as_deref()
                .map(|t| canonicalize_id("thread_id", t))
                .transpose()?,
        },
        DeepLinkTarget::PullRequest {
            environment_id,
            repository,
            number,
            host,
        } => CanonicalPushRoute::PullRequest {
            environment_id: Some(canonicalize_id("environment_id", &environment_id)?),
            machine_id: mach,
            repository: Some(validate_repo_slug(&repository)?),
            number: Some(number),
            host: host
                .as_deref()
                .map(|h| canonicalize_id("pr_host", h))
                .transpose()?,
            thread_id: q_id(&["thread", "threadId"])?,
        },
        DeepLinkTarget::Settings { section } => CanonicalPushRoute::Settings {
            section: section
                .as_deref()
                .map(|s| canonicalize_id("section", s))
                .transpose()?,
        },
    })
}

fn decode_push_segment(raw: &str) -> Result<String, NotificationError> {
    if has_residual_path_escape(raw) {
        return Err(NotificationError::InvalidPayload {
            reason: "push deep link segment contains forbidden percent escape".into(),
        });
    }
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(NotificationError::InvalidPayload {
                    reason: "malformed percent escape in push deep link".into(),
                });
            }
            let (Some(hi), Some(lo)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            ) else {
                return Err(NotificationError::InvalidPayload {
                    reason: "malformed percent escape in push deep link".into(),
                });
            };
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    let decoded = String::from_utf8(out).map_err(|_| NotificationError::InvalidPayload {
        reason: "push deep link segment is not valid UTF-8".into(),
    })?;
    canonicalize_id("url.segment", &decoded)
}

fn encode_query_pair(key: &str, value: &str) -> String {
    let mut ser = url::form_urlencoded::Serializer::new(String::new());
    ser.append_pair(key, value);
    ser.finish()
}

pub(super) fn build_canonical_path(route: &CanonicalPushRoute) -> Option<String> {
    match route {
        CanonicalPushRoute::Thread {
            environment_id,
            thread_id,
            ..
        } => match environment_id {
            Some(env) => Some(format!("threads/{env}/{thread_id}")),
            None => Some(format!("threads/{thread_id}")),
        },
        CanonicalPushRoute::Bot {
            environment_id,
            bot_id,
            ..
        } => match (environment_id, bot_id) {
            (Some(env), Some(bot)) => Some(format!("bot/{env}/{bot}")),
            (None, Some(bot)) => Some(format!("bot/{bot}")),
            (Some(env), None) => Some(format!("bots?{}", encode_query_pair("env", env))),
            (None, None) => Some("bots".into()),
        },
        CanonicalPushRoute::Decision {
            environment_id,
            decision_id,
            request_id,
            ..
        } => match (environment_id, request_id.as_ref().or(decision_id.as_ref())) {
            (Some(env), Some(id)) => Some(format!("decisions/{env}/{id}")),
            (None, Some(id)) => Some(format!("decisions/{id}")),
            _ => Some("inbox?filter=approvals".into()),
        },
        CanonicalPushRoute::Handoff {
            environment_id,
            handoff_id,
            ..
        } => match (environment_id, handoff_id) {
            (Some(env), Some(id)) => Some(format!("handoffs/{env}/{id}")),
            (None, Some(id)) => Some(format!("handoffs/{id}")),
            _ => Some("inbox?filter=handoffs".into()),
        },
        CanonicalPushRoute::PullRequest {
            environment_id,
            repository,
            number,
            ..
        } => match (environment_id, repository, number) {
            (Some(env), Some(repo), Some(num)) => Some(format!("prs/{env}/{repo}/{num}")),
            (Some(env), None, Some(num)) => Some(format!("prs/{env}/{num}")),
            _ => Some("inbox".into()),
        },
        CanonicalPushRoute::Artifact {
            environment_id,
            artifact_id,
            ..
        } => match environment_id {
            Some(env) => Some(format!("artifacts/{env}/{artifact_id}")),
            None => Some(format!("artifacts/{artifact_id}")),
        },
        CanonicalPushRoute::Inbox { filter, .. } => match filter {
            Some(f) => Some(format!("inbox?{}", encode_query_pair("filter", f))),
            None => Some("inbox".into()),
        },
        CanonicalPushRoute::Pairing { .. } => Some("pair".into()),
        CanonicalPushRoute::Settings { section } => match section {
            Some(sec) => Some(format!("settings/{sec}")),
            None => Some("settings".into()),
        },
        CanonicalPushRoute::Page { address } => Some(address.clone()),
        CanonicalPushRoute::SilentDismiss { .. } | CanonicalPushRoute::Ignore { .. } => None,
    }
}

pub(super) fn parse_positive_u64(raw: &str) -> Result<u64, NotificationError> {
    let n = raw
        .parse::<u64>()
        .map_err(|_| NotificationError::InvalidPayload {
            reason: "pull request number must be a positive integer".into(),
        })?;
    if n == 0 {
        return Err(NotificationError::InvalidPayload {
            reason: "pull request number must be >= 1".into(),
        });
    }
    Ok(n)
}

pub(super) fn validate_repo_slug(raw: &str) -> Result<String, NotificationError> {
    let trimmed = raw.trim();
    // GitLab puts a repository into groups: "group/subgroup/name".
    let parts = trimmed
        .split('/')
        .map(|part| canonicalize_id("repository", part))
        .collect::<Result<Vec<_>, _>>()?;
    if parts.len() < 2 || trimmed.len() > 256 {
        return Err(NotificationError::InvalidPayload {
            reason: "pull request repository must be `owner/name`".into(),
        });
    }
    Ok(parts.join("/"))
}
