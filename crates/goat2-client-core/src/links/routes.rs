use url::Url;

use super::parser::{
    ALLOWED_UNIVERSAL_HOSTS, MAX_ID_SEGMENT_BYTES, contains_control_char,
    contains_dangerous_residual_escape, validate_segment_safety,
};
use super::{BlockedLinkReason, DeepLinkError, DeepLinkTarget};

const MAX_INVITE_CODE_BYTES: usize = 1024;
const MAX_RELAY_HINT_BYTES: usize = 256;

/// Validate any [`DeepLinkTarget`] (including foreign-constructed push-tap targets across FFI)
/// against length, control-character, traversal, and relay-scheme invariants.
pub fn validate_target(target: &DeepLinkTarget) -> Result<(), DeepLinkError> {
    match target {
        DeepLinkTarget::Thread {
            environment_id,
            thread_id,
            message_id,
        } => {
            validate_segment_safety(environment_id)?;
            validate_segment_safety(thread_id)?;
            if let Some(msg) = message_id {
                validate_segment_safety(msg)?;
            }
        }
        DeepLinkTarget::Bot {
            environment_id,
            bot_id,
            task_id,
        } => {
            if let Some(env) = environment_id {
                validate_segment_safety(env)?;
            }
            if let Some(bot) = bot_id {
                validate_segment_safety(bot)?;
            }
            if let Some(task) = task_id {
                validate_segment_safety(task)?;
            }
        }
        DeepLinkTarget::Inbox {
            environment_id,
            filter,
        } => {
            if let Some(env) = environment_id {
                validate_segment_safety(env)?;
            }
            if let Some(f) = filter {
                if f.len() > 64 {
                    return Err(DeepLinkError::Blocked {
                        reason: BlockedLinkReason::MalformedTarget,
                        detail: "inbox filter exceeds maximum length".into(),
                    });
                }
                validate_segment_safety(f)?;
            }
        }
        DeepLinkTarget::Pairing {
            invite_code,
            relay_hint,
        } => {
            if let Some(code) = invite_code {
                if code.is_empty() || code.len() > MAX_INVITE_CODE_BYTES {
                    return Err(DeepLinkError::Blocked {
                        reason: BlockedLinkReason::MalformedTarget,
                        detail: "pairing invite code length is invalid".into(),
                    });
                }
                if contains_control_char(code) {
                    return Err(DeepLinkError::Blocked {
                        reason: BlockedLinkReason::UnsafeCharacters,
                        detail: "pairing invite code contains control characters".into(),
                    });
                }
            }
            if let Some(relay) = relay_hint {
                validate_relay_hint_str(relay)?;
            }
        }
        DeepLinkTarget::Approval {
            environment_id,
            request_id,
            thread_id,
        } => {
            validate_segment_safety(environment_id)?;
            validate_segment_safety(request_id)?;
            if let Some(thr) = thread_id {
                validate_segment_safety(thr)?;
            }
        }
        DeepLinkTarget::PullRequest {
            environment_id,
            repository,
            number,
            host,
        } => {
            validate_segment_safety(environment_id)?;
            if *number == 0 {
                return Err(DeepLinkError::Blocked {
                    reason: BlockedLinkReason::MalformedTarget,
                    detail: "pull request number must be greater than zero".into(),
                });
            }
            if repository.len() > MAX_ID_SEGMENT_BYTES
                || contains_control_char(repository)
                || !is_valid_repo_slug(repository)
            {
                return Err(DeepLinkError::Blocked {
                    reason: BlockedLinkReason::MalformedTarget,
                    detail: "pull request repository must be a valid `owner/name` slug".into(),
                });
            }
            if let Some(h) = host {
                if h.len() > 128 {
                    return Err(DeepLinkError::Blocked {
                        reason: BlockedLinkReason::MalformedTarget,
                        detail: "pull request host exceeds maximum length".into(),
                    });
                }
                validate_segment_safety(h)?;
            }
        }
        DeepLinkTarget::Settings { section } => {
            if let Some(sec) = section {
                validate_settings_section(sec)?;
            }
        }
    }
    Ok(())
}

pub(super) fn route_segments_to_target(
    head: &str,
    rest: &[String],
    parsed: &Url,
) -> Result<DeepLinkTarget, DeepLinkError> {
    let target =
        match head {
            "threads" | "thread" => {
                if rest.len() == 2 {
                    let message_id = query_id_param(parsed, "message", MAX_ID_SEGMENT_BYTES)?;
                    DeepLinkTarget::Thread {
                        environment_id: rest[0].clone(),
                        thread_id: rest[1].clone(),
                        message_id,
                    }
                } else if rest.len() == 4 && rest[2].eq_ignore_ascii_case("approvals") {
                    DeepLinkTarget::Approval {
                        environment_id: rest[0].clone(),
                        thread_id: Some(rest[1].clone()),
                        request_id: rest[3].clone(),
                    }
                } else {
                    return Err(DeepLinkError::Blocked {
                        reason: BlockedLinkReason::MalformedTarget,
                        detail: "thread link requires environment_id and thread_id".into(),
                    });
                }
            }
            "bot" | "bots" => match rest.len() {
                0 => DeepLinkTarget::Bot {
                    environment_id: query_id_param(parsed, "env", MAX_ID_SEGMENT_BYTES)?,
                    bot_id: query_id_param(parsed, "bot", MAX_ID_SEGMENT_BYTES)?,
                    task_id: query_id_param(parsed, "task", MAX_ID_SEGMENT_BYTES)?,
                },
                2 => DeepLinkTarget::Bot {
                    environment_id: Some(rest[0].clone()),
                    bot_id: Some(rest[1].clone()),
                    task_id: query_id_param(parsed, "task", MAX_ID_SEGMENT_BYTES)?,
                },
                3 => DeepLinkTarget::Bot {
                    environment_id: Some(rest[0].clone()),
                    bot_id: Some(rest[1].clone()),
                    task_id: Some(rest[2].clone()),
                },
                _ => {
                    return Err(DeepLinkError::Blocked {
                        reason: BlockedLinkReason::MalformedTarget,
                        detail: "bot link has unexpected path segments".into(),
                    });
                }
            },
            "inbox" => {
                if !rest.is_empty() {
                    return Err(DeepLinkError::Blocked {
                        reason: BlockedLinkReason::MalformedTarget,
                        detail: "inbox link does not accept extra path segments".into(),
                    });
                }
                DeepLinkTarget::Inbox {
                    environment_id: query_id_param(parsed, "env", MAX_ID_SEGMENT_BYTES)?,
                    filter: query_id_param(parsed, "filter", 64)?,
                }
            }
            "decisions" | "approvals" => match rest.len() {
                0 => DeepLinkTarget::Inbox {
                    environment_id: query_id_param(parsed, "env", MAX_ID_SEGMENT_BYTES)?,
                    filter: Some("approvals".into()),
                },
                2 => DeepLinkTarget::Approval {
                    environment_id: rest[0].clone(),
                    request_id: rest[1].clone(),
                    thread_id: query_id_param(parsed, "thread", MAX_ID_SEGMENT_BYTES)?,
                },
                _ => {
                    return Err(DeepLinkError::Blocked {
                        reason: BlockedLinkReason::MalformedTarget,
                        detail: "approval link requires environment_id and request_id".into(),
                    });
                }
            },
            "pair" => {
                if !rest.is_empty() {
                    return Err(DeepLinkError::Blocked {
                        reason: BlockedLinkReason::MalformedTarget,
                        detail: "pair link does not accept extra path segments".into(),
                    });
                }
                check_https_pen_invite(parsed)?;
                let invite_code = query_param(parsed, "pen", MAX_INVITE_CODE_BYTES)?
                    .or(query_param(parsed, "code", MAX_INVITE_CODE_BYTES)?);
                let relay_hint = query_relay_hint(parsed)?;
                DeepLinkTarget::Pairing {
                    invite_code,
                    relay_hint,
                }
            }
            "connections" if rest.len() == 1 && rest[0].eq_ignore_ascii_case("new") => {
                let invite_code = query_param(parsed, "pen", MAX_INVITE_CODE_BYTES)?;
                let relay_hint = query_relay_hint(parsed)?;
                DeepLinkTarget::Pairing {
                    invite_code,
                    relay_hint,
                }
            }
            "pr" | "prs" | "pull-requests" => parse_pr_target(rest, parsed)?,
            "settings" => parse_settings_target(rest)?,
            _ => {
                return Err(DeepLinkError::Blocked {
                    reason: BlockedLinkReason::MalformedTarget,
                    detail: "unrecognized deep-link route".into(),
                });
            }
        };
    validate_target(&target)?;
    Ok(target)
}

fn query_param(parsed: &Url, name: &str, max_len: usize) -> Result<Option<String>, DeepLinkError> {
    for (k, v) in parsed.query_pairs() {
        if k == name {
            let trimmed = v.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            if contains_control_char(trimmed) {
                return Err(DeepLinkError::Blocked {
                    reason: BlockedLinkReason::UnsafeCharacters,
                    detail: format!("query parameter `{name}` contains control characters"),
                });
            }
            if trimmed.len() > max_len {
                return Err(DeepLinkError::Blocked {
                    reason: BlockedLinkReason::MalformedTarget,
                    detail: format!("query parameter `{name}` exceeds maximum length"),
                });
            }
            return Ok(Some(trimmed.to_owned()));
        }
    }
    Ok(None)
}

/// An `https://` pairing link comes from a web page or a printed QR: its `pen` must be one base64url value, and a
/// pairing-only host must carry one.
fn check_https_pen_invite(parsed: &Url) -> Result<(), DeepLinkError> {
    if parsed.scheme() != "https" {
        return Ok(());
    }
    let mut pens = parsed.query_pairs().filter(|(k, _)| k == "pen");
    let is_valid = match (pens.next(), pens.next()) {
        (Some((_, pen)), None) => {
            !pen.is_empty()
                && pen
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        }
        (None, _) => parsed
            .host_str()
            .is_some_and(|host| ALLOWED_UNIVERSAL_HOSTS.contains(&host)),
        (Some(_), Some(_)) => false,
    };
    if is_valid {
        Ok(())
    } else {
        Err(DeepLinkError::Blocked {
            reason: BlockedLinkReason::MalformedTarget,
            detail: "https pairing link requires one base64url `pen` parameter".into(),
        })
    }
}

fn query_id_param(
    parsed: &Url,
    name: &str,
    max_len: usize,
) -> Result<Option<String>, DeepLinkError> {
    let Some(val) = query_param(parsed, name, max_len)? else {
        return Ok(None);
    };
    if val == "."
        || val == ".."
        || val.contains('/')
        || val.contains('\\')
        || contains_dangerous_residual_escape(&val)
    {
        return Err(DeepLinkError::Blocked {
            reason: BlockedLinkReason::PathTraversal,
            detail: format!("query parameter `{name}` contains forbidden path characters"),
        });
    }
    Ok(Some(val))
}

fn query_relay_hint(parsed: &Url) -> Result<Option<String>, DeepLinkError> {
    let Some(val) = query_param(parsed, "relay", MAX_RELAY_HINT_BYTES)? else {
        return Ok(None);
    };
    validate_relay_hint_str(&val)?;
    Ok(Some(val))
}

pub(super) fn validate_relay_hint_str(val: &str) -> Result<(), DeepLinkError> {
    if val.is_empty() || val.len() > MAX_RELAY_HINT_BYTES {
        return Err(DeepLinkError::Blocked {
            reason: BlockedLinkReason::MalformedTarget,
            detail: "relay hint length is invalid".into(),
        });
    }
    if contains_control_char(val) {
        return Err(DeepLinkError::Blocked {
            reason: BlockedLinkReason::UnsafeCharacters,
            detail: "relay hint contains control characters".into(),
        });
    }
    let relay_url = Url::parse(val).map_err(|_| DeepLinkError::Blocked {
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
    Ok(())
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
        && !contains_dangerous_residual_escape(owner)
        && !contains_dangerous_residual_escape(name)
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
    validate_settings_section(&section)?;
    Ok(DeepLinkTarget::Settings {
        section: Some(section),
    })
}

fn validate_settings_section(section: &str) -> Result<(), DeepLinkError> {
    if section.is_empty()
        || section.len() > 64
        || !section
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_'))
    {
        return Err(DeepLinkError::Blocked {
            reason: BlockedLinkReason::MalformedTarget,
            detail: "settings section contains invalid characters".into(),
        });
    }
    Ok(())
}
