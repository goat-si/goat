//! Restricted fail-closed workflow parser: strict JSON and a small block YAML subset.
//! Unsupported YAML constructs are refused rather than guessed.
use super::super::super::transport::{RestReply, raw_failure};
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};

fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
fn valid_branch(s: &str) -> bool {
    !s.is_empty()
        && s.encode_utf16().count() <= 255
        && !s.contains("..")
        && !s.contains("@{")
        && !s
            .chars()
            .any(|c| c <= ' ' || c == '\u{7f}' || "~^:?*[\\".contains(c))
        && s.split('/').all(|p| {
            !p.is_empty()
                && !p.starts_with(['.', '-'])
                && !p.ends_with('.')
                && !p.ends_with(".lock")
        })
}
fn body(reply: RestReply) -> Result<Value, ForgeError> {
    if reply.status != 200 || reply.invalid_utf8() {
        return Err(ForgeError::Transport);
    }
    reply
        .json()
        .filter(Value::is_object)
        .ok_or(ForgeError::Transport)
}
async fn get(cx: &Ctx, path: String) -> Result<Value, ForgeError> {
    body(
        cx.rest(Rest::get("dispatchWorkflow", path).max_bytes(262144))
            .await
            .map_err(|e| raw_failure(&e))?,
    )
}
fn valid_short(value: &str, max: usize) -> bool {
    value.encode_utf16().count() <= max && !value.chars().any(char::is_control)
}
fn inputs(source: &[u8], values: &Map<String, Value>) -> Option<Map<String, Value>> {
    if source.len() > 65536 {
        return None;
    }
    let document =
        super::strict_json::parse(source).or_else(|| super::strict_yaml::parse(source))?;
    let on = document.as_object()?.get("on")?;
    let fields = if on.as_str() == Some("workflow_dispatch")
        || on
            .as_array()
            .is_some_and(|a| a.iter().any(|v| v == "workflow_dispatch"))
    {
        None
    } else {
        let dispatch = on.as_object()?.get("workflow_dispatch")?;
        if dispatch.is_null() {
            None
        } else {
            let object = dispatch.as_object()?;
            match object.get("inputs") {
                None | Some(Value::Null) => None,
                Some(v) => Some(v.as_object()?),
            }
        }
    };
    let mut result = Map::new();
    let empty = Map::new();
    let fields = fields.unwrap_or(&empty);
    if fields.len() > 10 || values.keys().any(|k| !fields.contains_key(k)) {
        return None;
    }
    for (name, raw) in fields {
        let mut chars = name.bytes();
        if name.len() > 100
            || !chars
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
            || !chars.all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
        {
            return None;
        }
        let field = raw.as_object()?;
        let kind = field
            .get("type")
            .map(Value::as_str)
            .unwrap_or(Some("string"))?;
        if !["string", "boolean", "choice", "number", "environment"].contains(&kind) {
            return None;
        }
        if field
            .get("description")
            .is_some_and(|v| v.as_str().is_none_or(|s| !valid_short(s, 512)))
            || field.get("required").is_some_and(|v| !v.is_boolean())
        {
            return None;
        }
        let options = field.get("options");
        if kind == "choice" {
            let options = options?.as_array()?;
            let mut seen = std::collections::HashSet::new();
            if options.is_empty()
                || options.len() > 50
                || !options.iter().all(|v| {
                    v.as_str()
                        .is_some_and(|s| !s.is_empty() && valid_short(s, 256) && seen.insert(s))
                })
            {
                return None;
            }
        } else if options.is_some() {
            return None;
        }
        let default = match field.get("default") {
            None | Some(Value::Null) => None,
            Some(Value::String(v)) => Some(v.clone()),
            Some(Value::Bool(v)) => Some(v.to_string()),
            Some(Value::Number(v)) => Some(v.to_string()),
            _ => return None,
        };
        let check = |v: &str| {
            valid_short(v, 1024)
                && match kind {
                    "boolean" => v == "true" || v == "false",
                    "choice" => options
                        .and_then(Value::as_array)
                        .is_some_and(|a| a.iter().any(|o| o.as_str() == Some(v))),
                    "number" => {
                        !v.trim().is_empty() && v.trim().parse::<f64>().is_ok_and(f64::is_finite)
                    }
                    _ => true,
                }
        };
        if default.as_deref().is_some_and(|v| !check(v)) {
            return None;
        }
        match values.get(name) {
            None => {
                if field.get("required") == Some(&Value::Bool(true)) && default.is_none() {
                    return None;
                }
            }
            Some(Value::String(v)) if v.is_empty() => {
                if field.get("required") == Some(&Value::Bool(true)) && default.is_none() {
                    return None;
                }
            }
            Some(Value::String(v)) if check(v) => {
                result.insert(name.clone(), json!(v));
            }
            _ => return None,
        }
    }
    Some(result)
}
pub(super) async fn dispatch(
    cx: &Ctx,
    target: &Target<'_>,
    input: &Map<String, Value>,
) -> Result<(), ForgeError> {
    let workflow_id = input
        .get("workflowId")
        .and_then(Value::as_u64)
        .filter(|n| *n > 0 && *n <= 9_007_199_254_740_991)
        .ok_or(ForgeError::WritePrecondition)?;
    let values = input
        .get("workflowInputs")
        .and_then(Value::as_object)
        .ok_or(ForgeError::WritePrecondition)?;
    if !target.valid_sha(false)
        || !target.repo.eq_ignore_ascii_case(target.head_repo)
        || !valid_branch(target.branch)
    {
        return Err(ForgeError::WritePrecondition);
    }
    let base = target.path()?;
    let ref_path = format!(
        "{base}/git/ref/heads/{}",
        target
            .branch
            .split('/')
            .map(encode)
            .collect::<Vec<_>>()
            .join("/")
    );
    if get(cx, ref_path.clone()).await?["object"]["sha"].as_str() != Some(target.sha) {
        return Err(ForgeError::WritePrecondition);
    }
    let listed = get(cx, format!("{base}/actions/workflows?per_page=30")).await?;
    let flows = listed["workflows"]
        .as_array()
        .ok_or(ForgeError::Transport)?;
    if listed["total_count"].as_u64().is_none() {
        return Err(ForgeError::Transport);
    }
    let mut found = None;
    for flow in flows.iter().take(30) {
        let Some(id) = flow["id"]
            .as_u64()
            .filter(|n| *n > 0 && *n <= 9_007_199_254_740_991)
        else {
            continue;
        };
        let Some(name) = flow["name"]
            .as_str()
            .filter(|s| !s.is_empty() && valid_short(s, 256))
        else {
            continue;
        };
        let _ = name;
        let Some(path) = flow["path"].as_str().filter(|s| valid_short(s, 512)) else {
            continue;
        };
        if flow["state"] != "active" {
            continue;
        }
        let Some(filename) = path.strip_prefix(".github/workflows/") else {
            continue;
        };
        if filename.is_empty()
            || !filename
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
            || !(filename.to_ascii_lowercase().ends_with(".yml")
                || filename.to_ascii_lowercase().ends_with(".yaml"))
        {
            continue;
        }
        let file = match get(
            cx,
            format!("{base}/contents/{path}?ref={}", encode(target.sha)),
        )
        .await
        {
            Ok(v) => v,
            Err(ForgeError::NotFound) => continue,
            Err(e) => return Err(e),
        };
        let Some(content) = file["content"].as_str().filter(|s| s.len() <= 100000) else {
            continue;
        };
        if file["encoding"] != "base64" {
            continue;
        }
        let encoded = content.replace(['\r', '\n'], "");
        let Ok(bytes) = STANDARD.decode(&encoded) else {
            continue;
        };
        if STANDARD.encode(&bytes) != encoded {
            continue;
        }
        if id == workflow_id {
            found = inputs(&bytes, values);
        }
    }
    let selected = found.ok_or(ForgeError::WritePrecondition)?;
    if get(cx, ref_path).await?["object"]["sha"].as_str() != Some(target.sha) {
        return Err(ForgeError::WritePrecondition);
    }
    let reply = cx
        .rest(
            Rest::new(
                "dispatchWorkflow",
                ForgeMethod::Post,
                format!("{base}/actions/workflows/{workflow_id}/dispatches"),
            )
            .max_bytes(262144)
            .body(json!({"ref":target.branch,"inputs":selected})),
        )
        .await
        .map_err(|e| raw_failure(&e))?;
    if reply.status != 204 {
        return Err(ForgeError::Transport);
    }
    Ok(())
}
