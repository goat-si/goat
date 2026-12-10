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
/// The values to dispatch for one workflow file (helper `listDispatchWorkflows` +
/// `validateDispatchInputs`): `None` refuses (not dispatchable, unreadable, or invalid values).
fn inputs(source: &[u8], values: &Map<String, Value>) -> Option<Map<String, Value>> {
    let source = std::str::from_utf8(source).ok()?;
    let fields = super::super::super::ci::dispatch_inputs(source).ok()??;
    validate_inputs(&fields, values)
}

/// `validateDispatchInputs`: only declared names, required values present unless defaulted,
/// short strings, and booleans, choices and numbers in their form; empty values are dropped.
fn validate_inputs(fields: &[Value], values: &Map<String, Value>) -> Option<Map<String, Value>> {
    if values.len() > 10
        || values
            .keys()
            .any(|key| !fields.iter().any(|field| field["name"] == key.as_str()))
    {
        return None;
    }
    let mut result = Map::new();
    for field in fields {
        let name = field["name"].as_str()?;
        let kind = field["type"].as_str()?;
        let required = field["required"] == true;
        let defaulted = field.get("defaultValue").is_some_and(|v| !v.is_null());
        match values.get(name) {
            None => {
                if required && !defaulted {
                    return None;
                }
            }
            Some(Value::String(value)) if value.is_empty() => {
                if required && !defaulted {
                    return None;
                }
            }
            Some(Value::String(value)) => {
                let valid = valid_short(value, 1024)
                    && match kind {
                        "boolean" => value == "true" || value == "false",
                        "choice" => field["options"]
                            .as_array()
                            .is_some_and(|o| o.iter().any(|v| v.as_str() == Some(value))),
                        "number" => !value.trim().is_empty() && js_number(value),
                        _ => true,
                    };
                if !valid {
                    return None;
                }
                result.insert(name.to_owned(), json!(value));
            }
            Some(_) => return None,
        }
    }
    Some(result)
}

#[cfg(test)]
pub(super) fn validate_for_tests(
    fields: &[Value],
    values: &Map<String, Value>,
) -> Option<Map<String, Value>> {
    validate_inputs(fields, values)
}

/// `Number.isFinite(Number(value))` for a trimmed, non-empty string.
fn js_number(value: &str) -> bool {
    let trimmed = value.trim();
    let hex =
        |digits: &str, radix| !digits.is_empty() && u128::from_str_radix(digits, radix).is_ok();
    if let Some(digits) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        return hex(digits, 16);
    }
    if let Some(digits) = trimmed
        .strip_prefix("0o")
        .or_else(|| trimmed.strip_prefix("0O"))
    {
        return hex(digits, 8);
    }
    if let Some(digits) = trimmed
        .strip_prefix("0b")
        .or_else(|| trimmed.strip_prefix("0B"))
    {
        return hex(digits, 2);
    }
    !trimmed.contains(['i', 'I', 'n', 'N']) && trimmed.parse::<f64>().is_ok_and(f64::is_finite)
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
