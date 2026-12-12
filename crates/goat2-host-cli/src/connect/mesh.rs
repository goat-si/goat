//! Mesh membership commands: `invite` (machine and phone), `join`, `leave` and `revoke`.

use std::path::Path;

use chrono::{SecondsFormat, Utc};
use goat2_contracts::{
    ConnectActionResult, ConnectInvite, ConnectInviteStatus, ConnectJoinResult, ConnectRevokeResult,
};
use serde_json::{Value, json};

use super::account::{load_local_account_state, save_local_account_state};
use super::pen_control::{PenControlTransport, map_pen_error, serialize_outcome};
use super::validate::{millis_to_rfc3339, non_empty_id, validate_join_token, validate_target_id};
use super::{
    COMPROMISED_ROTATION_WARNING, DEFAULT_INVITE_TTL_SECS, MAX_INVITE_TTL_SECS, MIN_INVITE_TTL_SECS,
};
use crate::cli::CliOutcome;
use crate::cli::client::scrub_text;

pub(super) async fn execute_phone_invite(data_dir: &Path, ttl_secs: u64) -> CliOutcome {
    if ttl_secs != DEFAULT_INVITE_TTL_SECS {
        return CliOutcome::error(
            "invalid_arguments",
            "--ttl cannot be combined with --phone (phone pairing invites use a host-managed TTL)",
        );
    }

    let mut client = match crate::cli::client::HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };
    let res = client.create_phone_invite().await;
    client.close().await;

    let phone_invite = match res {
        Ok(inv) => inv,
        Err(err) => return err,
    };

    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    CliOutcome::Applied(json!({
        "inviteId": phone_invite.invite_id,
        "kind": "phone",
        "qr": phone_invite.qr,
        "code": phone_invite.qr,
        "uri": phone_invite.qr,
        "createdAt": now,
        "expiresAt": phone_invite.expires_at,
        "singleUse": true,
        "status": ConnectInviteStatus::Active,
    }))
}

pub(super) async fn execute_invite(
    ttl_secs: u64,
    transport: &dyn PenControlTransport,
) -> CliOutcome {
    if !(MIN_INVITE_TTL_SECS..=MAX_INVITE_TTL_SECS).contains(&ttl_secs) {
        return CliOutcome::error(
            "invalid_arguments",
            format!(
                "--ttl must be between {MIN_INVITE_TTL_SECS} and {MAX_INVITE_TTL_SECS} seconds"
            ),
        );
    }

    let ttl_ms = ttl_secs.saturating_mul(1000);
    let reply = match transport
        .call(json!({ "op": "invite", "ttlMs": ttl_ms }))
        .await
    {
        Ok(val) => val,
        Err(err) => return map_pen_error(err, &[]),
    };

    let Some(code) = reply
        .get("token")
        .or_else(|| reply.get("code"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 2048 && s.bytes().all(|b| (33..=126).contains(&b)))
    else {
        return CliOutcome::error(
            "protocol_error",
            "Pen node returned an invite without a valid code",
        );
    };

    let now = Utc::now();
    let created_at = now.to_rfc3339_opts(SecondsFormat::Secs, true);
    let expires_at = reply
        .get("expiresAt")
        .and_then(|v| {
            v.as_str()
                .filter(|s| goat2_contracts::serde_util::is_rfc3339(s))
                .map(str::to_owned)
                .or_else(|| v.as_i64().and_then(millis_to_rfc3339))
        })
        .unwrap_or_else(|| {
            (now + chrono::Duration::seconds(ttl_secs as i64))
                .to_rfc3339_opts(SecondsFormat::Secs, true)
        });

    let invite_id = reply
        .get("id")
        .or_else(|| reply.get("inviteId"))
        .and_then(Value::as_str)
        .and_then(|s| validate_target_id(s).ok())
        .unwrap_or_else(|| format!("inv-{}", &uuid::Uuid::new_v4().simple().to_string()[..16]));

    let uri = reply
        .get("uri")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= 2048 && s.bytes().all(|b| (33..=126).contains(&b)))
        .map(str::to_owned)
        .or_else(|| {
            let candidate = format!("goat2://connect/join?code={code}");
            (candidate.len() <= 2048).then_some(candidate)
        });

    let invite = ConnectInvite {
        invite_id,
        mesh_id: non_empty_id(reply.get("meshId").and_then(Value::as_str)),
        node_id: non_empty_id(reply.get("nodeId").and_then(Value::as_str)),
        code: code.to_owned(),
        uri,
        created_at,
        expires_at,
        single_use: reply
            .get("singleUse")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        status: ConnectInviteStatus::Active,
    };

    match serde_json::to_value(&invite) {
        Ok(val) => CliOutcome::Applied(val),
        Err(err) => CliOutcome::error(
            "serialization_error",
            scrub_text(
                &format!("failed to encode invite: {err}"),
                &[code.to_owned()],
            ),
        ),
    }
}

pub(super) async fn execute_join(
    raw_token: &str,
    name: Option<&str>,
    transport: &dyn PenControlTransport,
) -> CliOutcome {
    let secrets = vec![raw_token.to_owned()];
    let token = match validate_join_token(raw_token) {
        Ok(t) => t,
        Err(msg) => return CliOutcome::error("invalid_join_token", msg),
    };
    let mut secrets = secrets;
    if token != raw_token {
        secrets.push(token.clone());
    }

    let clean_name = match name {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty()
                || trimmed.encode_utf16().count() > 256
                || trimmed.chars().any(char::is_control)
                || trimmed.contains(['\u{2028}', '\u{2029}'])
            {
                return CliOutcome::error(
                    "invalid_arguments",
                    "machine name must be non-empty printable text (at most 256 UTF-16 units)",
                );
            }
            match pen_node_name(trimmed) {
                Some(name) => Some(name),
                None => {
                    return CliOutcome::error(
                        "invalid_arguments",
                        format!(
                            "machine name {trimmed:?} has no letters or digits a Pen 2 name can use; give 1-32 of a-z 0-9 - _ . starting with a letter or digit, for example --name mac-mini"
                        ),
                    );
                }
            }
        }
        None => None,
    };

    let mut req = json!({
        "op": "join",
        "token": token,
    });
    if let Some(ref n) = clean_name {
        req["name"] = Value::String(n.clone());
    }

    let reply = match transport.call(req).await {
        Ok(val) => val,
        Err(err) => return map_pen_error(err, &secrets),
    };

    let member_count = reply
        .get("members")
        .and_then(|m| m.as_array().map(|a| a.len() as u64).or_else(|| m.as_u64()))
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(1);

    let result = ConnectJoinResult {
        joined: true,
        mesh_id: non_empty_id(reply.get("meshId").and_then(Value::as_str)),
        node_id: non_empty_id(
            reply
                .get("self")
                .and_then(Value::as_str)
                .or_else(|| reply.get("nodeId").and_then(Value::as_str)),
        ),
        name: clean_name.or_else(|| {
            reply
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        }),
        member_count,
    };

    match serde_json::to_value(&result) {
        Ok(mut val) => {
            crate::control::redact_value(&mut val, &secrets);
            CliOutcome::Applied(val)
        }
        Err(err) => CliOutcome::error(
            "serialization_error",
            scrub_text(&format!("failed to encode join result: {err}"), &secrets),
        ),
    }
}

pub(super) async fn execute_leave(
    data_dir: &Path,
    force: bool,
    transport: &dyn PenControlTransport,
) -> CliOutcome {
    let mut mesh_id: Option<String> = None;
    if !force && let Ok(ls) = transport.call(json!({ "op": "ls" })).await {
        mesh_id = non_empty_id(ls.get("meshId").and_then(Value::as_str));
        let member_count = ls
            .get("members")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0);
        let bound = ls.get("account").is_some_and(|a| !a.is_null());
        if member_count > 1 || bound {
            return CliOutcome::NeedsApproval {
                handoff_id: None,
                message: "Leaving this mesh revokes this machine's node key; re-run with --force to confirm.".to_owned(),
                details: Some(json!({
                    "action": "connect.leave",
                    "meshId": mesh_id,
                    "memberCount": member_count,
                    "accountBound": bound,
                    "confirmFlag": "--force",
                })),
            };
        }
    }

    let reply = match transport.call(json!({ "op": "leave" })).await {
        Ok(val) => val,
        Err(err) => return map_pen_error(err, &[]),
    };
    if mesh_id.is_none() {
        mesh_id = non_empty_id(reply.get("meshId").and_then(Value::as_str));
    }

    let mut local = load_local_account_state(data_dir);
    if local.mesh_id.is_some() || local.bound_at.is_some() {
        local.mesh_id = None;
        local.bound_at = None;
        let _ = save_local_account_state(data_dir, &local);
    }

    let result = ConnectActionResult {
        action: "leave".to_owned(),
        ok: true,
        message: "Left mesh and removed local node membership.".to_owned(),
        mesh_id,
        target_id: None,
        account: Some(local),
    };
    serialize_outcome(&result)
}


/// Most bytes of a Pen 2 node name (pen/internal/ident ValidName).
const PEN_NAME_MAX: usize = 32;

/// The Pen 2 node name for a machine name: 1-32 of a-z 0-9 - _ ., starting with a letter or digit (Pen refuses any
/// other with only `invalid name "Mac mini"`, #5517). Letters are lowercased and anything else becomes one `-`, so
/// "Mac mini" joins as `mac-mini`; None when nothing usable is left (no ASCII letter or digit).
fn pen_node_name(raw: &str) -> Option<String> {
    let mut name = String::with_capacity(raw.len().min(PEN_NAME_MAX));
    for c in raw.chars() {
        let c = c.to_ascii_lowercase();
        let keep = c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '.');
        if keep {
            name.push(c);
        } else if !name.is_empty() && !name.ends_with('-') {
            name.push('-');
        }
    }
    let start = name.find(|c: char| c.is_ascii_alphanumeric())?;
    let mut name = name[start..].to_owned();
    name.truncate(PEN_NAME_MAX);
    let name = name.trim_end_matches(['-', '_', '.']);
    (!name.is_empty()).then(|| name.to_owned())
}

fn sanitize_single_line_message(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{2028}' | '\u{2029}'))
        .collect()
}

fn format_compromised_revoke_message(base: &str) -> String {
    const MAX_MESSAGE_CHARS: usize = 512;
    let clean_base = sanitize_single_line_message(base);
    let suffix = COMPROMISED_ROTATION_WARNING;
    if clean_base.is_empty() {
        return suffix.to_owned();
    }
    let sep = " ";
    let combined = format!("{clean_base}{sep}{suffix}");
    if combined.chars().count() <= MAX_MESSAGE_CHARS {
        return combined;
    }
    let budget = MAX_MESSAGE_CHARS.saturating_sub(suffix.chars().count() + sep.len() + 3);
    let truncated: String = clean_base.chars().take(budget).collect();
    let truncated = truncated.trim_end();
    if truncated.is_empty() {
        suffix.to_owned()
    } else {
        format!("{truncated}...{sep}{suffix}")
    }
}

pub(super) fn phone_revoke_frame(req_id: &str, target_id: &str) -> goat2_contracts::ClientFrame {
    goat2_contracts::ClientFrame::RemovePhones {
        req_id: req_id.to_owned(),
        client_request_id: req_id.to_owned(),
        phone_ids: vec![target_id.to_owned()],
    }
}

pub(super) async fn execute_revoke(
    data_dir: &Path,
    raw_target: &str,
    compromised: bool,
    transport: &dyn PenControlTransport,
) -> CliOutcome {
    let target_id = match validate_target_id(raw_target) {
        Ok(id) => id,
        Err(msg) => return CliOutcome::error("invalid_target_id", msg),
    };

    // Resolve nodeId -> signPub when Pen's `ls` lists the target as a mesh member (or as an
    // already-revoked/departed member when `--compromised` is set).
    let mut subject = target_id.clone();
    let target_kind = "member".to_owned();
    if let Ok(ls) = transport.call(json!({ "op": "ls" })).await {
        let mut matched = false;
        if let Some(members) = ls.get("members").and_then(Value::as_array) {
            for member in members {
                let node_id = member.get("nodeId").and_then(Value::as_str);
                let sign_pub = member.get("signPub").and_then(Value::as_str);
                let is_self = member.get("self").and_then(Value::as_bool) == Some(true);
                if node_id == Some(target_id.as_str()) || sign_pub == Some(target_id.as_str()) {
                    if is_self {
                        return CliOutcome::error(
                            "cannot_revoke_self",
                            "cannot revoke this machine's own node; use `goat2 connect leave` instead",
                        );
                    }
                    if let Some(sp) = sign_pub.filter(|s| !s.is_empty()) {
                        subject = sp.to_owned();
                    }
                    matched = true;
                    break;
                }
            }
        }
        if !matched
            && compromised
            && let Some(revoked_list) = ls.get("revoked").and_then(Value::as_array)
        {
            for member in revoked_list {
                let node_id = member.get("nodeId").and_then(Value::as_str);
                let sign_pub = member.get("signPub").and_then(Value::as_str);
                if node_id == Some(target_id.as_str()) || sign_pub == Some(target_id.as_str()) {
                    if let Some(sp) = sign_pub.filter(|s| !s.is_empty()) {
                        subject = sp.to_owned();
                    }
                    break;
                }
            }
        }
    }

    // Check if the target matches a paired phone in `<data_dir>/mesh/phones.json`.
    let phones_path = data_dir.join("mesh").join("phones.json");
    if let Ok(bytes) = std::fs::read(&phones_path)
        && let Ok(val) = serde_json::from_slice::<Value>(&bytes)
        && val
            .get("phones")
            .and_then(Value::as_array)
            .is_some_and(|arr| {
                arr.iter()
                    .any(|p| p.get("id").and_then(Value::as_str) == Some(target_id.as_str()))
            })
    {
        let mut client = match crate::cli::client::HostClient::connect(data_dir).await {
            Ok(client) => client,
            Err(err) => return err,
        };
        let req_id = client.next_id("remove-phone");
        let frame = phone_revoke_frame(&req_id, &target_id);
        let result = client
            .send_command(&req_id, &frame, crate::cli::client::COMMAND_TIMEOUT)
            .await;
        client.close().await;
        if let Err(err) = result {
            return err;
        }
        return serialize_outcome(&ConnectRevokeResult {
            message: format!("Revoked device {target_id}."),
            target_id,
            revoked: true,
            target_kind: "device".to_owned(),
        });
    }

    let mut req = json!({ "op": "revoke", "subject": subject });
    if compromised {
        req["compromised"] = Value::Bool(true);
    }
    let reply = match transport.call(req).await {
        Ok(val) => val,
        Err(err) => return map_pen_error(err, &[]),
    };

    let base_message = reply
        .get("message")
        .and_then(Value::as_str)
        .map(sanitize_single_line_message)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if compromised {
                format!("Revoked compromised {target_kind} {target_id} and any keys it admitted.")
            } else {
                format!("Revoked {target_kind} {target_id}.")
            }
        });
    let message = if compromised {
        format_compromised_revoke_message(&base_message)
    } else {
        base_message
    };

    let result = ConnectRevokeResult {
        target_id,
        revoked: true,
        target_kind,
        message,
    };
    serialize_outcome(&result)
}
