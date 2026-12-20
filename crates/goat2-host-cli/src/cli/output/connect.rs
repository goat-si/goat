//! Human rendering for `goat2 connect` results.

use super::*;

pub(super) fn render_connect_human(
    value: &Value,
    command: &crate::connect::ConnectCommand,
) -> Option<String> {
    use crate::connect::ConnectCommand;
    match command {
        ConnectCommand::Status => {
            let host_running = value.get("hostRunning")?.as_bool()?;
            let mut lines = Vec::new();
            if host_running {
                let pid = value
                    .get("pid")
                    .and_then(Value::as_u64)
                    .map(|p| p.to_string())
                    .unwrap_or_else(|| "-".to_owned());
                let owner = value
                    .get("owner")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                let version = value
                    .get("version")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                lines.push(format!(
                    "Host: running (pid {pid}, owner {owner}, version {version})"
                ));
                if let Some(ws_url) = value.get("wsUrl").and_then(Value::as_str) {
                    lines.push(format!("WebSocket: {ws_url}"));
                }
            } else {
                let reason = value
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("not running");
                lines.push(format!("Host: stopped ({reason})"));
            }
            if let Some(data_dir) = value.get("dataDir").and_then(Value::as_str) {
                lines.push(format!("Data directory: {data_dir}"));
            }
            let pen_node = value
                .get("penNodeId")
                .and_then(Value::as_str)
                .unwrap_or("not configured");
            lines.push(format!("Pen node: {pen_node}"));
            let mesh = value
                .get("meshId")
                .and_then(Value::as_str)
                .unwrap_or("none");
            let linked = value
                .get("linkedMachines")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let paired = value
                .get("pairedDevices")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            lines.push(format!(
                "Mesh: {mesh} (linked machines: {linked}, paired devices: {paired})"
            ));
            let relay_mode = value
                .get("relayMode")
                .and_then(Value::as_str)
                .unwrap_or("offline");
            lines.push(format!("Relay mode: {relay_mode}"));
            if let Some(acct) = value.get("account") {
                let status = acct
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("anonymous");
                let label = acct
                    .get("profile")
                    .and_then(|p| p.get("email").or_else(|| p.get("displayName")))
                    .and_then(Value::as_str)
                    .or_else(|| acct.get("accountId").and_then(Value::as_str));
                if let Some(who) = label {
                    lines.push(format!("Account: {status} ({who})"));
                } else {
                    lines.push(format!("Account: {status}"));
                }
            }
            if let Some(hint) = value.get("hint").and_then(Value::as_str) {
                lines.push(format!("Hint: {hint}"));
            }
            Some(lines.join("\n"))
        }
        ConnectCommand::Invite { phone, wait, .. } => {
            if *phone && *wait {
                let device = value
                    .get("deviceName")
                    .and_then(Value::as_str)
                    .unwrap_or("Phone");
                let platform = value
                    .get("platform")
                    .and_then(Value::as_str)
                    .unwrap_or("mobile");
                let pairing_id = value
                    .get("pairingId")
                    .and_then(Value::as_str)
                    .unwrap_or("-");
                let accepted = value
                    .get("accepted")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if accepted {
                    return Some(format!(
                        "Paired phone {device} ({platform}, pairing ID {pairing_id})."
                    ));
                }
                return Some(format!(
                    "Declined phone pairing for {device} ({platform}, pairing ID {pairing_id})."
                ));
            }
            let invite = value.get("invite").unwrap_or(value);
            let invite_id = invite.get("inviteId")?.as_str()?;
            let expires_at = invite
                .get("expiresAt")
                .and_then(Value::as_str)
                .unwrap_or("-");
            let status = invite
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("active");
            let is_phone = *phone
                || invite.get("kind").and_then(Value::as_str) == Some("phone")
                || invite.get("qr").is_some();
            if is_phone {
                let qr = invite
                    .get("qr")
                    .or_else(|| invite.get("uri"))
                    .or_else(|| invite.get("code"))
                    .and_then(Value::as_str)?;
                let lines = [
                    format!("Phone invite ID: {invite_id}"),
                    format!("Pair URI / QR: {qr}"),
                    format!("Expires: {expires_at}"),
                    format!("Status: {status}"),
                    "Scan this QR/URI in the GOAT mobile app and confirm the pairing code on this host.".to_owned(),
                    "On a headless host, run `goat2 connect invite --phone --wait` or inspect/approve with `goat2 connect phone pending`.".to_owned(),
                ];
                return Some(lines.join("\n"));
            }
            let code = invite.get("code")?.as_str()?;
            let mut lines = vec![format!("Invite ID: {invite_id}"), format!("Code: {code}")];
            if let Some(uri) = invite.get("uri").and_then(Value::as_str) {
                lines.push(format!("URI: {uri}"));
            }
            lines.push(format!("Expires: {expires_at}"));
            lines.push(format!("Status: {status}"));
            Some(lines.join("\n"))
        }
        ConnectCommand::Phone(phone_cmd) => render_phone_human(value, phone_cmd),
        ConnectCommand::Join { .. } => {
            let mesh = value.get("meshId").and_then(Value::as_str).unwrap_or("-");
            let node = value.get("nodeId").and_then(Value::as_str).unwrap_or("-");
            let count = value
                .get("memberCount")
                .and_then(Value::as_u64)
                .unwrap_or(1);
            if let Some(name) = value.get("name").and_then(Value::as_str) {
                Some(format!(
                    "Joined mesh {mesh} as {node} ({name}, {count} members)."
                ))
            } else {
                Some(format!("Joined mesh {mesh} as {node} ({count} members)."))
            }
        }
        ConnectCommand::Login { .. } => {
            let provider = value.get("provider")?.as_str()?;
            let login_url = value.get("loginUrl")?.as_str()?;
            let mut lines = vec![
                format!("Login provider: {provider}"),
                format!("Login URL: {login_url}"),
            ];
            if let Some(uri) = value.get("verificationUri").and_then(Value::as_str) {
                lines.push(format!("Verification URI: {uri}"));
            }
            if let Some(code) = value.get("userCode").and_then(Value::as_str) {
                lines.push(format!("User code: {code}"));
            }
            if let Some(exp) = value.get("expiresAt").and_then(Value::as_str) {
                lines.push(format!("Expires: {exp}"));
            }
            if let Some(status) = value
                .get("account")
                .and_then(|a| a.get("status"))
                .and_then(Value::as_str)
            {
                lines.push(format!("Account status: {status}"));
            }
            Some(lines.join("\n"))
        }
        ConnectCommand::Logout { .. }
        | ConnectCommand::Unbind
        | ConnectCommand::Leave { .. }
        | ConnectCommand::Redeem { .. } => {
            let msg = value.get("message")?.as_str()?;
            Some(msg.to_owned())
        }
        ConnectCommand::Revoke { compromised, .. } => {
            let msg = value.get("message")?.as_str()?;
            if *compromised {
                let base_msg = msg
                    .strip_suffix(crate::connect::COMPROMISED_ROTATION_WARNING)
                    .or_else(|| msg.split_once(" ACTION REQUIRED:").map(|(head, _)| head))
                    .unwrap_or(msg)
                    .trim_end();
                let header = if base_msg.is_empty() {
                    String::new()
                } else {
                    format!("{base_msg}\n\n")
                };
                return Some(format!(
                    "{header}\
WARNING: Target was revoked as COMPROMISED. Mandatory key & credential rotation required:\n\
  - Rotate SSH keys and authorized keys on all remaining machines.\n\
  - Rotate provider API keys, tokens, and stored secrets accessible to this node.\n\
  - Rotate inbound webhook signing secrets and revoke/re-issue active guest share links.\n\
  - Review linked account sessions and lock mesh admissions if unauthorized access is suspected."
                ));
            }
            Some(msg.to_owned())
        }
        ConnectCommand::JoinQr => {
            let state = value.get("state")?.as_str()?;
            if state != "pending_approval" {
                return Some(format!(
                    "This machine is not waiting for approval to join a mesh (state: {state})."
                ));
            }
            if value.get("shownOnTerminal").and_then(Value::as_bool) == Some(true) {
                Some("Waiting for approval. When the QR above expires, run goat2 connect join-qr again for a new one.".to_owned())
            } else {
                Some("This machine waits for approval. The approval QR and its code are shown only when you run goat2 connect join-qr yourself, at a terminal in your own SSH session; never in a pipe, --json output or a GOAT agent's shell.".to_owned())
            }
        }
    }
}

fn render_phone_human(value: &Value, cmd: &crate::connect::ConnectPhoneCommand) -> Option<String> {
    use crate::connect::ConnectPhoneCommand;
    match cmd {
        ConnectPhoneCommand::List => {
            let phones = value.get("phones")?.as_array()?;
            if phones.is_empty() {
                return Some("No paired phones.".to_owned());
            }
            let mut lines = Vec::new();
            for p in phones {
                let id = p.get("id").and_then(Value::as_str).unwrap_or("-");
                let name = p.get("name").and_then(Value::as_str).unwrap_or("Phone");
                let platform = p
                    .get("platform")
                    .and_then(Value::as_str)
                    .unwrap_or("mobile");
                let connected = p.get("connected").and_then(Value::as_bool).unwrap_or(false);
                let state = if connected { "connected" } else { "offline" };
                let paired_at = p.get("pairedAt").and_then(Value::as_str).unwrap_or("-");
                lines.push(format!(
                    "{id}  {name} ({platform}, {state}, paired {paired_at})"
                ));
            }
            Some(lines.join("\n"))
        }
        ConnectPhoneCommand::Pending => {
            let requests = value.get("requests")?.as_array()?;
            if requests.is_empty() {
                return Some("No pending phone pairing or admission requests.".to_owned());
            }
            if value.get("shownOnTerminal").and_then(Value::as_bool) == Some(true) {
                let count = requests.len();
                let noun = if count == 1 { "request" } else { "requests" };
                return Some(format!(
                    "Shown {count} pending phone {noun} on your terminal. Verify the 6-digit code on your phone before approving."
                ));
            }
            let mut lines = Vec::new();
            for req in requests {
                let id = req.get("id").and_then(Value::as_str).unwrap_or("-");
                let kind = req
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or("account_admit");
                let device = req
                    .get("deviceName")
                    .and_then(Value::as_str)
                    .unwrap_or("Phone");
                let platform = req
                    .get("platform")
                    .and_then(Value::as_str)
                    .unwrap_or("mobile");
                let expires_at = req.get("expiresAt").and_then(Value::as_str).unwrap_or("-");
                let mut detail = format!(
                    "Request {id} [{kind}]: {device} ({platform})\n  Verification code: <shown only on an interactive terminal>"
                );
                if let Some(email) = req.get("email").and_then(Value::as_str) {
                    detail.push_str(&format!("\n  Account: {email}"));
                }
                if let Some(fp) = req.get("fingerprint").and_then(Value::as_str) {
                    detail.push_str(&format!("\n  Fingerprint: {fp}"));
                }
                detail.push_str(&format!(
                    "\n  Expires: {expires_at}\n  Approve: goat2 connect phone approve {id} --verify-code <6-digit>\n  Deny:    goat2 connect phone deny {id}"
                ));
                lines.push(detail);
            }
            Some(lines.join("\n\n"))
        }
        ConnectPhoneCommand::Approve { .. } | ConnectPhoneCommand::Deny { .. } => {
            let id = value.get("id").and_then(Value::as_str).unwrap_or("-");
            let state = value.get("state").and_then(Value::as_str).unwrap_or("-");
            let device = value
                .get("deviceName")
                .and_then(Value::as_str)
                .unwrap_or("Phone");
            let platform = value
                .get("platform")
                .and_then(Value::as_str)
                .unwrap_or("mobile");
            if let Some(device_id) = value.get("deviceId").and_then(Value::as_str) {
                Some(format!(
                    "Phone request {id} ({device}, {platform}) {state} (device ID: {device_id})."
                ))
            } else {
                Some(format!(
                    "Phone request {id} ({device}, {platform}) {state}."
                ))
            }
        }
    }
}
