use url::Url;

use super::parser::{MAX_ID_SEGMENT_BYTES, contains_raw_control_char};
use super::{BlockedLinkReason, DeepLinkError, DeepLinkTarget};

pub(super) fn route_segments_to_target(
    head: &str,
    rest: &[String],
    parsed: &Url,
) -> Result<DeepLinkTarget, DeepLinkError> {
    match head {
        "threads" | "thread" => {
            if rest.len() == 2 {
                let message_id = query_id_param(parsed, "message", MAX_ID_SEGMENT_BYTES)?;
                Ok(DeepLinkTarget::Thread {
                    environment_id: rest[0].clone(),
                    thread_id: rest[1].clone(),
                    message_id,
                })
            } else if rest.len() == 4 && rest[2].eq_ignore_ascii_case("approvals") {
                Ok(DeepLinkTarget::Approval {
                    environment_id: rest[0].clone(),
                    thread_id: Some(rest[1].clone()),
                    request_id: rest[3].clone(),
                })
            } else {
                Err(DeepLinkError::Blocked {
                    reason: BlockedLinkReason::MalformedTarget,
                    detail: "thread link requires environment_id and thread_id".into(),
                })
            }
        }
        "bot" | "bots" => match rest.len() {
            0 => Ok(DeepLinkTarget::Bot {
                environment_id: query_id_param(parsed, "env", MAX_ID_SEGMENT_BYTES)?,
                bot_id: query_id_param(parsed, "bot", MAX_ID_SEGMENT_BYTES)?,
                task_id: query_id_param(parsed, "task", MAX_ID_SEGMENT_BYTES)?,
            }),
            2 => Ok(DeepLinkTarget::Bot {
                environment_id: Some(rest[0].clone()),
                bot_id: Some(rest[1].clone()),
                task_id: query_id_param(parsed, "task", MAX_ID_SEGMENT_BYTES)?,
            }),
            3 => Ok(DeepLinkTarget::Bot {
                environment_id: Some(rest[0].clone()),
                bot_id: Some(rest[1].clone()),
                task_id: Some(rest[2].clone()),
            }),
            _ => Err(DeepLinkError::Blocked {
                reason: BlockedLinkReason::MalformedTarget,
                detail: "bot link has unexpected path segments".into(),
            }),
        },
        "inbox" => {
            if !rest.is_empty() {
                return Err(DeepLinkError::Blocked {
                    reason: BlockedLinkReason::MalformedTarget,
                    detail: "inbox link does not accept extra path segments".into(),
                });
            }
            Ok(DeepLinkTarget::Inbox {
                environment_id: query_id_param(parsed, "env", MAX_ID_SEGMENT_BYTES)?,
                filter: query_id_param(parsed, "filter", 64)?,
            })
        }
        "decisions" | "approvals" => match rest.len() {
            0 => Ok(DeepLinkTarget::Inbox {
                environment_id: query_id_param(parsed, "env", MAX_ID_SEGMENT_BYTES)?,
                filter: Some("approvals".into()),
            }),
            2 => Ok(DeepLinkTarget::Approval {
                environment_id: rest[0].clone(),
                request_id: rest[1].clone(),
                thread_id: query_id_param(parsed, "thread", MAX_ID_SEGMENT_BYTES)?,
            }),
            _ => Err(DeepLinkError::Blocked {
                reason: BlockedLinkReason::MalformedTarget,
                detail: "approval link requires environment_id and request_id".into(),
            }),
        },
        "pair" => {
            if !rest.is_empty() {
                return Err(DeepLinkError::Blocked {
                    reason: BlockedLinkReason::MalformedTarget,
                    detail: "pair link does not accept extra path segments".into(),
                });
            }
            let invite_code =
                query_param(parsed, "pen", 1024)?.or(query_param(parsed, "code", 1024)?);
            let relay_hint = query_relay_hint(parsed)?;
            Ok(DeepLinkTarget::Pairing {
                invite_code,
                relay_hint,
            })
        }
        "connections" if rest.len() == 1 && rest[0].eq_ignore_ascii_case("new") => {
            let invite_code = query_param(parsed, "pen", 1024)?;
            let relay_hint = query_relay_hint(parsed)?;
            Ok(DeepLinkTarget::Pairing {
                invite_code,
                relay_hint,
            })
        }
        "pr" | "prs" | "pull-requests" => parse_pr_target(rest, parsed),
        "settings" => parse_settings_target(rest),
        _ => Err(DeepLinkError::Blocked {
            reason: BlockedLinkReason::MalformedTarget,
            detail: "unrecognized deep-link route".into(),
        }),
    }
}

fn query_param(parsed: &Url, name: &str, max_len: usize) -> Result<Option<String>, DeepLinkError> {
    for (k, v) in parsed.query_pairs() {
        if k == name {
            let trimmed = v.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            if trimmed.len() > max_len || contains_raw_control_char(trimmed) {
                return Err(DeepLinkError::Blocked {
                    reason: BlockedLinkReason::MalformedTarget,
                    detail: format!("query parameter `{name}` is invalid"),
                });
            }
            return Ok(Some(trimmed.to_owned()));
        }
    }
    Ok(None)
}

fn query_id_param(
    parsed: &Url,
    name: &str,
    max_len: usize,
) -> Result<Option<String>, DeepLinkError> {
    let Some(val) = query_param(parsed, name, max_len)? else {
        return Ok(None);
    };
    if val == "." || val == ".." || val.contains('/') || val.contains('\\') {
        return Err(DeepLinkError::Blocked {
            reason: BlockedLinkReason::PathTraversal,
            detail: format!("query parameter `{name}` contains forbidden path characters"),
        });
    }
    Ok(Some(val))
}

fn query_relay_hint(parsed: &Url) -> Result<Option<String>, DeepLinkError> {
    let Some(val) = query_param(parsed, "relay", 256)? else {
        return Ok(None);
    };
    let relay_url = Url::parse(&val).map_err(|_| DeepLinkError::Blocked {
        reason: BlockedLinkReason::MalformedTarget,
        detail: "relay hint must be a valid wss:// or https:// URL".into(),
    })?;
    if !matches!(relay_url.scheme(), "wss" | "https") {
        return Err(DeepLinkError::Blocked {
            reason: BlockedLinkReason::DangerousScheme,
            detail: "relay hint must use wss:// or https:// scheme".into(),
        });
    }
    if !relay_url.username().is_empty()
        || relay_url.password().is_some()
        || relay_url.host_str().is_none()
    {
        return Err(DeepLinkError::Blocked {
            reason: BlockedLinkReason::MalformedTarget,
            detail: "relay hint must not contain userinfo and must include a host".into(),
        });
    }
    Ok(Some(val))
}

fn parse_pr_target(rest: &[String], parsed: &Url) -> Result<DeepLinkTarget, DeepLinkError> {
    let host = query_id_param(parsed, "host", 128)?;
    match rest.len() {
        4 => {
            let number = parse_positive_pr_number(&rest[3])?;
            Ok(DeepLinkTarget::PullRequest {
                environment_id: rest[0].clone(),
                repository: format!("{}/{}", rest[1], rest[2]),
                number,
                host,
            })
        }
        2 => {
            let number = parse_positive_pr_number(&rest[1])?;
            let repository =
                query_param(parsed, "repo", MAX_ID_SEGMENT_BYTES)?.ok_or_else(|| {
                    DeepLinkError::Blocked {
                        reason: BlockedLinkReason::MalformedTarget,
                        detail: "short pull request link requires `repo` query parameter".into(),
                    }
                })?;
            if !is_valid_repo_slug(&repository) {
                return Err(DeepLinkError::Blocked {
                    reason: BlockedLinkReason::MalformedTarget,
                    detail: "pull request `repo` query parameter must be `owner/name`".into(),
                });
            }
            Ok(DeepLinkTarget::PullRequest {
                environment_id: rest[0].clone(),
                repository,
                number,
                host,
            })
        }
        _ => Err(DeepLinkError::Blocked {
            reason: BlockedLinkReason::MalformedTarget,
            detail: "pull request link requires environment, repository, and number".into(),
        }),
    }
}

fn parse_positive_pr_number(raw: &str) -> Result<u64, DeepLinkError> {
    let number = raw.parse::<u64>().map_err(|_| DeepLinkError::Blocked {
        reason: BlockedLinkReason::MalformedTarget,
        detail: "pull request number must be a positive integer".into(),
    })?;
    if number == 0 {
        return Err(DeepLinkError::Blocked {
            reason: BlockedLinkReason::MalformedTarget,
            detail: "pull request number must be greater than zero".into(),
        });
    }
    Ok(number)
}

fn is_valid_repo_slug(repo: &str) -> bool {
    let mut parts = repo.split('/');
    let (Some(owner), Some(name), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    !owner.is_empty()
        && !name.is_empty()
        && owner != "."
        && owner != ".."
        && name != "."
        && name != ".."
        && !owner.contains('\\')
        && !name.contains('\\')
}

fn parse_settings_target(rest: &[String]) -> Result<DeepLinkTarget, DeepLinkError> {
    if rest.is_empty() {
        return Ok(DeepLinkTarget::Settings { section: None });
    }
    if rest.len() != 1 {
        return Err(DeepLinkError::Blocked {
            reason: BlockedLinkReason::MalformedTarget,
            detail: "settings link accepts at most one section segment".into(),
        });
    }
    let section = rest[0].to_ascii_lowercase();
    if section.len() > 64
        || !section
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_'))
    {
        return Err(DeepLinkError::Blocked {
            reason: BlockedLinkReason::MalformedTarget,
            detail: "settings section contains invalid characters".into(),
        });
    }
    Ok(DeepLinkTarget::Settings {
        section: Some(section),
    })
}
