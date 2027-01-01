//! A control action sent as the `ClientFrame` of the same name, and how a plan hides the secrets it carries.

use std::collections::hash_map::RandomState;
use std::fmt;
use std::hash::BuildHasher;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{ControlWrite, PlanError, control};
use crate::ClientFrame;

const HOST_FIELDS: [&str; 3] = ["reqId", "clientRequestId", "machine"];
/// What names the thing an action changes, most telling first.
const SUBJECTS: [&str; 11] = [
    "driver",
    "instanceId",
    "name",
    "id",
    "botId",
    "receiptId",
    "path",
    "threadId",
    "target",
    "deviceId",
    "pairingId",
];
const MASK: &str = "[hidden:";

/// An action of the registry with the arguments its frame takes. Its JSON and its `Debug` text hide every secret.
#[derive(Clone, PartialEq, Eq)]
pub struct ListedFrame {
    id: &'static str,
    subject: String,
    frame: Box<ClientFrame>,
}

impl ListedFrame {
    pub(super) fn new(mut args: Value) -> Result<Self, PlanError> {
        let id = (args["type"].as_str())
            .and_then(control)
            .filter(|control| control.write == ControlWrite::Frame)
            .ok_or(PlanError::UnknownAction)?
            .id;
        let refused = PlanError::Arguments(id);
        if HOST_FIELDS.iter().any(|field| args.get(field).is_some()) {
            return Err(refused);
        }
        args["reqId"] = json!("plan");
        args["clientRequestId"] = json!("plan");
        let frame = ClientFrame::deserialize(&args).map_err(|_| refused.clone())?;
        // A phone's picture and input belong to its live view.
        let is_relay = matches!(&frame, ClientFrame::DeviceSettings { request, .. } if request.is_phone_relay());
        let sent = serde_json::to_value(&frame).map_err(|_| refused.clone())?;
        if is_relay || !keeps(&args, &args, &sent, &mut Vec::new()) {
            return Err(refused);
        }
        let subject = SUBJECTS.iter().find_map(|field| args[field].as_str());
        Ok(Self {
            id,
            subject: subject.unwrap_or_default().to_owned(),
            frame: Box::new(frame),
        })
    }

    pub fn id(&self) -> &'static str {
        self.id
    }

    /// What the action changes, by its own id. Empty when it names nothing.
    pub fn subject(&self) -> &str {
        &self.subject
    }

    pub fn to_frame(&self, client_request_id: &str) -> Result<ClientFrame, PlanError> {
        let refused = |_| PlanError::Arguments(self.id);
        let mut frame = serde_json::to_value(&self.frame).map_err(refused)?;
        frame["reqId"] = json!("mcp");
        frame["clientRequestId"] = json!(client_request_id);
        serde_json::from_value(frame).map_err(refused)
    }

    pub(super) fn sent(&self) -> Value {
        json!(self.frame)
    }
}

impl Serialize for ListedFrame {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut value = json!(self.frame);
        if let Some(fields) = value.as_object_mut() {
            fields.retain(|field, _| !HOST_FIELDS.contains(&field.as_str()));
            if self.id == "upsert_mcp_server"
                && let Some(server) = fields.get_mut("server")
            {
                mask_mcp_server(server);
            }
        }
        masked(value).serialize(serializer)
    }
}

impl fmt::Debug for ListedFrame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", json!(self))
    }
}

enum PathStep {
    Key(String),
    Index(usize),
}

/// Whether the frame took everything that was given. A field it does not know is left out when it
/// is written back; an omitted empty value (`null`, `false`, `[]`, `{}`) is accepted only when
/// probing `ClientFrame` proves the field is genuinely known.
fn keeps(root: &Value, given: &Value, sent: &Value, path: &mut Vec<PathStep>) -> bool {
    match (given, sent) {
        (Value::Object(given), Value::Object(sent)) => given.iter().all(|(field, value)| {
            path.push(PathStep::Key(field.clone()));
            let ok = match sent.get(field) {
                Some(sent) => keeps(root, value, sent, path),
                None => is_empty(value) && is_known_frame_field(root, path),
            };
            path.pop();
            ok
        }),
        (Value::Array(given), Value::Array(sent)) => {
            given.len() == sent.len()
                && given.iter().zip(sent).enumerate().all(|(idx, (a, b))| {
                    path.push(PathStep::Index(idx));
                    let ok = keeps(root, a, b, path);
                    path.pop();
                    ok
                })
        }
        _ => true,
    }
}

fn is_known_frame_field(root: &Value, path: &[PathStep]) -> bool {
    let mut probed = root.clone();
    let Some(slot) = value_at_path_mut(&mut probed, path) else {
        return false;
    };
    *slot = json!([{"__goat_probe__": 1}]);
    let Ok(frame) = ClientFrame::deserialize(&probed) else {
        return true;
    };
    let Ok(sent) = serde_json::to_value(&frame) else {
        return false;
    };
    value_at_path(&sent, path).is_some_and(|v| !is_empty(v))
}

fn value_at_path<'a>(mut value: &'a Value, path: &[PathStep]) -> Option<&'a Value> {
    for step in path {
        value = match step {
            PathStep::Key(key) => value.as_object()?.get(key)?,
            PathStep::Index(idx) => value.as_array()?.get(*idx)?,
        };
    }
    Some(value)
}

fn value_at_path_mut<'a>(mut value: &'a mut Value, path: &[PathStep]) -> Option<&'a mut Value> {
    for step in path {
        value = match step {
            PathStep::Key(key) => value.as_object_mut()?.get_mut(key)?,
            PathStep::Index(idx) => value.as_array_mut()?.get_mut(*idx)?,
        };
    }
    Some(value)
}

fn is_empty(value: &Value) -> bool {
    matches!(value, Value::Null | Value::Bool(false))
        || value.as_array().is_some_and(Vec::is_empty)
        || value.as_object().is_some_and(|fields| fields.is_empty())
}

/// Whether a plan that did not decode may hold a secret. Its error must not quote it.
pub(super) fn may_hold_secret(plan: &Value) -> bool {
    match plan {
        Value::Object(fields)
            if plan["type"] == "update_setting" && plan["key"] != "mcpServers" =>
        {
            fields.len() != 3
        }
        Value::Object(fields) => (fields.iter()).any(|(field, value)| {
            holds_secret(field) || !matches!(value, Value::String(_)) && may_hold_secret(value)
        }),
        Value::Array(items) => items.iter().any(may_hold_secret),
        Value::String(_) => true,
        _ => false,
    }
}

pub(super) fn is_masked(value: &Value) -> bool {
    value.to_string().contains(MASK)
}

/// Whether it holds a secret or names one of this machine's Vault.
pub fn carries_secret(value: &Value) -> bool {
    masked(value.clone()) != *value || value.to_string().contains("\"secretRef\":")
}

/// The value with every secret replaced by a mark. The mark differs for another secret, so the plan hash still tells
/// them apart, and its key is new at each start, so nobody can test guesses against a saved mark.
pub fn masked(mut value: Value) -> Value {
    hide(&mut value, false);
    value
}

/// Fail-closed masking for `HostSettings.mcp_servers` maps (both persisted `McpServerConfig` and
/// write-only `McpServerInput`): masks every non-flag stdio argument value, every HTTP URL
/// userinfo, query parameter value, and fragment, and every secret value in `env`/`headers`.
pub fn mask_mcp_servers(mut value: Value) -> Value {
    match &mut value {
        Value::Object(servers) => {
            for server in servers.values_mut() {
                mask_mcp_server(server);
            }
        }
        other => hide(other, true),
    }
    value
}

fn mask_mcp_server(server: &mut Value) {
    let Some(fields) = server.as_object_mut() else {
        hide(server, true);
        return;
    };
    for (field, value) in fields.iter_mut() {
        match field.as_str() {
            "args" => match value {
                Value::Array(items) => {
                    for item in items {
                        match item {
                            Value::String(text) => *text = mask_mcp_arg(text),
                            other => hide(other, true),
                        }
                    }
                }
                other => hide(other, true),
            },
            "url" => match value {
                Value::String(text) => *text = mask_mcp_url(text),
                other => hide(other, true),
            },
            "secretRef" => {}
            _ => hide(value, holds_secret(field)),
        }
    }
}

fn is_single_mark(text: &str) -> bool {
    text.strip_prefix(MASK)
        .and_then(|rest| rest.strip_suffix(']'))
        .is_some_and(|hex| hex.len() == 16 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn is_pure_flag_name(token: &str) -> bool {
    if let Some(name) = token.strip_prefix("--") {
        return !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
    }
    token.len() == 2 && token.starts_with('-') && token.as_bytes()[1].is_ascii_alphabetic()
}

fn mask_mcp_arg(arg: &str) -> String {
    if is_single_mark(arg) || is_pure_flag_name(arg) {
        return arg.to_owned();
    }
    if let Some(sep_idx) = arg.find(['=', ':']) {
        let (prefix, rest) = arg.split_at(sep_idx);
        if is_pure_flag_name(prefix) {
            let sep = &rest[..1];
            let val = &rest[1..];
            if val.is_empty() || is_single_mark(val) {
                return arg.to_owned();
            }
            return format!("{prefix}{sep}{}", mark(val));
        }
    }
    mark(arg)
}

fn mask_mcp_url(url: &str) -> String {
    if is_single_mark(url) {
        return url.to_owned();
    }
    let Some((scheme, after_scheme)) = url.split_once("://") else {
        return mark(url);
    };
    let (before_frag, frag) = match after_scheme.split_once('#') {
        Some((head, f)) => (head, Some(f)),
        None => (after_scheme, None),
    };
    let (before_query, query) = match before_frag.split_once('?') {
        Some((head, q)) => (head, Some(q)),
        None => (before_frag, None),
    };
    let (authority, path) = match before_query.find('/') {
        Some(idx) => before_query.split_at(idx),
        None => (before_query, ""),
    };
    let mut out = format!("{scheme}://");
    if let Some((userinfo, host)) = authority.rsplit_once('@') {
        if userinfo.is_empty() || is_single_mark(userinfo) {
            out.push_str(userinfo);
        } else {
            out.push_str(&mark(userinfo));
        }
        out.push('@');
        out.push_str(host);
    } else {
        out.push_str(authority);
    }
    out.push_str(&hide_inside(path));
    if let Some(query) = query {
        out.push('?');
        for (idx, part) in query.split('&').enumerate() {
            if idx > 0 {
                out.push('&');
            }
            if part.is_empty() {
                continue;
            }
            if let Some((key, val)) = part.split_once('=') {
                out.push_str(key);
                out.push('=');
                if !val.is_empty() {
                    if is_single_mark(val) {
                        out.push_str(val);
                    } else {
                        out.push_str(&mark(val));
                    }
                }
            } else if is_single_mark(part) {
                out.push_str(part);
            } else {
                out.push_str(&mark(part));
            }
        }
    }
    if let Some(frag) = frag {
        out.push('#');
        if !frag.is_empty() {
            if is_single_mark(frag) {
                out.push_str(frag);
            } else {
                out.push_str(&mark(frag));
            }
        }
    }
    out
}

fn hide(value: &mut Value, secret: bool) {
    match value {
        Value::String(text) if text.contains(MASK) => {}
        Value::String(text) if secret => *text = mark(text),
        Value::String(text) => *text = hide_inside(text),
        Value::Array(items) => {
            let mut after_flag = false;
            for item in items {
                let is_flag = item
                    .as_str()
                    .filter(|text| text.starts_with('-') && !text.contains(['=', ' ']))
                    .is_some_and(names_secret);
                hide(item, secret || after_flag);
                after_flag = is_flag;
            }
        }
        Value::Object(fields) => {
            // The name of a Vault item stays, so a person sees which one they approve.
            for (field, value) in fields.iter_mut().filter(|(field, _)| *field != "secretRef") {
                hide(value, holds_secret(field));
            }
        }
        _ => {}
    }
}

fn mark(text: &str) -> String {
    static KEY: OnceLock<RandomState> = OnceLock::new();
    let mark = KEY.get_or_init(RandomState::new).hash_one(text);
    format!("{MASK}{mark:016x}]")
}

/// Hides what follows every secret name and = or :, and the sign-in of every address. In an address a value ends at the
/// next parameter, elsewhere at the end. The rest stays, so a person sees which program or server they approve.
fn hide_inside(text: &str) -> String {
    let (mut out, mut rest) = (String::with_capacity(text.len()), text);
    while let Some(at) = rest.find(['=', ':']) {
        let (head, tail) = rest.split_at(at + 1);
        out.push_str(head);
        rest = tail;
        let is_header = head.ends_with(':');
        let before = out[..out.len() - 1].trim_end();
        let is_name = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-');
        let name = before.rsplit(|c| !is_name(c)).next().unwrap_or_default();
        let end = if names_secret(name) && !(is_header && name.eq_ignore_ascii_case("key")) {
            let next = rest.find(['&', '#']).filter(|_| out.contains("://"));
            next.unwrap_or(rest.len())
        } else if let Some(address) = rest.strip_prefix("//").filter(|_| is_header) {
            let host_end = address.find(['/', '?', '#', '&']);
            let Some(user) = address[..host_end.unwrap_or(address.len())].rfind('@') else {
                continue;
            };
            out.push_str("//");
            rest = address;
            user
        } else {
            continue;
        };
        let (value, after) = rest.split_at(end);
        let shown = value.trim_start();
        out.push_str(&value[..value.len() - shown.len()]);
        if !shown.is_empty() {
            out.push_str(&mark(shown));
        }
        rest = after;
    }
    out + rest
}

/// Whether a value after this name in a text, or after this flag, is a secret.
fn names_secret(name: &str) -> bool {
    if matches!(name, "-H" | "-u" | "-p") {
        return true;
    }
    let name = name.trim_start_matches('-').to_lowercase();
    has_secret_part(&name)
        || matches!(
            &*name,
            "key"
                | "auth"
                | "authorization"
                | "cookie"
                | "sig"
                | "signature"
                | "header"
                | "user"
                | "pass"
                | "pwd"
                | "pat"
                | "cred"
                | "jwt"
        )
}

fn holds_secret(field: &str) -> bool {
    let field = field.to_lowercase();
    matches!(&*field, "value" | "email") || has_secret_part(&field)
}

fn has_secret_part(name: &str) -> bool {
    [
        "token",
        "secret",
        "password",
        "passwd",
        "apikey",
        "api_key",
        "api-key",
        "access_key",
        "access-key",
        "accesskey",
        "private_key",
        "private-key",
        "privatekey",
        "credential",
        "bearer",
    ]
    .iter()
    .any(|part| name.contains(part))
}
