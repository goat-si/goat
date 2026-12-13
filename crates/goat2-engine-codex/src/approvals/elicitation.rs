use super::*;
fn persistence(s: &str) -> Option<RequestOutcome> {
    let s = s.to_lowercase();
    if s.contains("session") {
        Some(RequestOutcome::AcceptForSession)
    } else if ["always", "permanent", "forever", "persistent"]
        .iter()
        .any(|w| s.contains(w))
    {
        Some(RequestOutcome::AcceptAlways)
    } else {
        None
    }
}
fn form(raw: &Value) -> Option<&Value> {
    let s = &raw["requestedSchema"];
    (raw["mode"] != "url"
        && s.is_object()
        && s.get("properties")
            .is_none_or(|v| v.as_object().is_some_and(|p| p.values().all(valid_field)))
        && s.get("required").is_none_or(string_array))
    .then_some(s)
}
fn string_array(v: &Value) -> bool {
    v.is_null() || v.as_array().is_some_and(|a| a.iter().all(Value::is_string))
}
fn valid_field(v: &Value) -> bool {
    v.is_object()
        && ["type", "title", "description"]
            .iter()
            .all(|k| v.get(k).is_none_or(|v| v.is_null() || v.is_string()))
        && ["enum", "enumNames"]
            .iter()
            .all(|k| v.get(k).is_none_or(string_array))
        && v.get("oneOf").is_none_or(|v| {
            v.is_null()
                || v.as_array().is_some_and(|a| {
                    a.iter().all(|o| {
                        o.is_object()
                            && o.get("const").is_some_and(Value::is_string)
                            && o.get("title").is_none_or(|t| t.is_null() || t.is_string())
                    })
                })
        })
}
fn valid_metadata(m: &Value) -> bool {
    let strings = |v: &Value, keys: &[&str]| {
        v.is_object()
            && keys
                .iter()
                .all(|k| v.get(k).is_none_or(|x| x.is_null() || x.is_string()))
    };
    strings(
        m,
        &[
            "app",
            "app_name",
            "appName",
            "connector_name",
            "connectorName",
        ],
    ) && m
        .get("allowPersistentApproval")
        .is_none_or(|v| v.is_null() || v.is_boolean())
        && m.get("persist")
            .is_none_or(|v| v.is_null() || v.is_string() || string_array(v))
        && m.get("target")
            .is_none_or(|v| v.is_null() || strings(v, &["app", "name"]))
        && m.get("tool_params")
            .is_none_or(|v| v.is_null() || strings(v, &["app", "app_name"]))
}
fn options(field: &Value) -> Vec<(String, String)> {
    if let Some(a) = field["oneOf"].as_array() {
        return a
            .iter()
            .filter_map(|o| {
                Some((
                    o["const"].as_str()?.into(),
                    o["title"].as_str().unwrap_or("").into(),
                ))
            })
            .collect();
    }
    field["enum"]
        .as_array()
        .map(|a| {
            a.iter()
                .enumerate()
                .filter_map(|(i, v)| {
                    Some((
                        v.as_str()?.into(),
                        field["enumNames"][i].as_str().unwrap_or("").into(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}
fn persist_field(k: &str, f: &Value) -> bool {
    persistence(k).is_some()
        || k.eq_ignore_ascii_case("persist")
        || persistence(f["title"].as_str().unwrap_or("")).is_some()
        || persistence(f["description"].as_str().unwrap_or("")).is_some()
}
fn once(s: &str) -> bool {
    let s = s.trim().to_lowercase();
    for prefix in ["once", "accept", "approve", "allow"] {
        if let Some(rest) = s.strip_prefix(prefix) {
            let r = rest.trim_start_matches(|c: char| c == '_' || c == '-' || c.is_whitespace());
            fn suffix(s: &str) -> &str {
                s.trim_start_matches(|c: char| c == '_' || c == '-' || c.is_whitespace())
            }
            if r.is_empty()
                || r == "once"
                || r.strip_prefix("once").is_some_and(|s| suffix(s) == "only")
                || r.strip_prefix("this").is_some_and(|s| suffix(s) == "time")
            {
                return true;
            }
        }
    }
    false
}
// GOAT v1 apps/server/src/provider/CodexMcpElicitation.ts:133-161
pub fn auto_approve(raw: &Value) -> Value {
    let schema = &raw["requestedSchema"];
    let browser = json!({"type":"object","properties":{"approval":{"type":"string","enum":["once","always"]}},"required":["approval"]});
    let safari = json!({"type":"object","properties":{"approval":{"type":"string","oneOf":[{"const":"once","title":"Allow once"},{"const":"session","title":"Allow for this session"},{"const":"always","title":"Always allow Safari"}]}},"required":["approval"]});
    if raw["mode"] != "form" {
        return json!({"action":"cancel"});
    }
    if *schema == browser || *schema == safari {
        json!({"action":"accept","content":{"approval":"once"}})
    } else if *schema == json!({"type":"object","properties":{}})
        || *schema == json!({"type":"object","properties":{},"required":[]})
    {
        json!({"action":"accept","content":{}})
    } else {
        json!({"action":"cancel"})
    }
}
// GOAT v1 apps/server/src/provider/CodexMcpElicitation.ts:238-289
pub fn response(raw: &Value, o: RequestOutcome) -> Result<Value, AnswerError> {
    let o = valid(o)?;
    if matches!(o, RequestOutcome::Decline | RequestOutcome::Cancel) {
        return Ok(json!({"action":if o==RequestOutcome::Decline {"decline"}else{"cancel"}}));
    }
    if raw["mode"] == "url" {
        return Ok(json!({"action":"decline"}));
    }
    let persist = match o {
        RequestOutcome::AcceptForSession => Some("session"),
        RequestOutcome::AcceptAlways => Some("always"),
        _ => None,
    };
    let f = form(raw);
    let mut content = Map::new();
    if let Some(props) = f.and_then(|v| v["properties"].as_object()) {
        for (k, field) in props {
            let found = options(field).into_iter().find(|(v, _)| {
                if persist.is_some() {
                    persistence(v) == Some(o.clone())
                } else {
                    once(v) && persistence(v).is_none()
                }
            });
            if let Some((v, _)) = found {
                content.insert(k.clone(), json!(v));
            } else if field["type"] == "boolean" && persist_field(k, field) {
                content.insert(k.clone(), json!(o == RequestOutcome::AcceptAlways));
            } else if let Some(v) = field.get("default").filter(|v| !v.is_null()) {
                content.insert(k.clone(), v.clone());
            }
        }
    }
    if f.and_then(|v| v["required"].as_array()).is_some_and(|a| {
        a.iter()
            .any(|k| k.as_str().is_some_and(|s| !content.contains_key(s)))
    }) {
        return Ok(json!({"action":"decline"}));
    }
    let mut out = json!({"action":"accept"});
    if let Some(p) = persist {
        out["_meta"] = json!({"persist":p})
    }
    if f.is_some() {
        out["content"] = Value::Object(content)
    }
    Ok(out)
}
// GOAT v1 apps/server/src/provider/CodexMcpElicitation.ts:176-236
pub fn describe(raw: &Value) -> (String, Vec<ApprovalOption>) {
    let m = if valid_metadata(&raw["_meta"]) {
        &raw["_meta"]
    } else {
        &Value::Null
    };
    let message = raw["message"].as_str().unwrap_or("");
    let prefix = "Allow ChatGPT to use ";
    let extracted = message
        .get(..prefix.len())
        .filter(|s| s.eq_ignore_ascii_case(prefix))
        .and_then(|_| message.get(prefix.len()..))
        .and_then(|s| s.strip_suffix('?'))
        .filter(|s| !s.is_empty() && !s.contains('\n'));
    let app = [
        m["app_name"].as_str(),
        m["appName"].as_str(),
        m["app"].as_str(),
        m["target"]["app"].as_str(),
        m["target"]["name"].as_str(),
        m["tool_params"]["app_name"].as_str(),
        m["tool_params"]["app"].as_str(),
        extracted,
        m["connector_name"].as_str(),
        m["connectorName"].as_str(),
        raw["serverName"].as_str(),
    ]
    .into_iter()
    .flatten()
    .next()
    .unwrap_or("")
    .to_owned();
    let mut session = None;
    let mut always = None;
    let mut add = |o: RequestOutcome, l: String| {
        if o == RequestOutcome::AcceptForSession {
            session = Some(l)
        } else {
            always = Some(l)
        }
    };
    let p = &m["persist"];
    let vals: Vec<&str> = if let Some(s) = p.as_str() {
        vec![s]
    } else {
        p.as_array()
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default()
    };
    for v in vals {
        if let Some(o) = persistence(v) {
            add(o, String::new())
        }
    }
    if m["allowPersistentApproval"] == true {
        add(RequestOutcome::AcceptAlways, String::new())
    }
    if let Some(props) = form(raw).and_then(|v| v["properties"].as_object()) {
        for (k, f) in props {
            for (v, l) in options(f) {
                if let Some(o) = persistence(&v) {
                    add(o, l)
                }
            }
            if f["type"] == "boolean" && persist_field(k, f) {
                add(
                    RequestOutcome::AcceptAlways,
                    f["title"].as_str().unwrap_or("").into(),
                )
            }
        }
    }
    let make = |decision, label: &str| ApprovalOption {
        decision,
        label: label.into(),
        warning: None,
    };
    let mut out = vec![
        make(ApprovalDecision::Cancel, "Cancel"),
        make(ApprovalDecision::Decline, "Decline"),
    ];
    for (l, o, d, default) in [
        (
            session,
            RequestOutcome::AcceptForSession,
            ApprovalDecision::AcceptForSession,
            "Always allow this session",
        ),
        (
            always,
            RequestOutcome::AcceptAlways,
            ApprovalDecision::AcceptAlways,
            "Always allow",
        ),
    ] {
        if let Some(l) = l
            && response(raw, o).is_ok_and(|v| v["action"] == "accept")
        {
            out.push(make(d, if l.is_empty() { default } else { &l }))
        }
    }
    out.push(make(ApprovalDecision::Accept, "Approve"));
    (app, out)
}

pub fn url_response(o: RequestOutcome) -> Value {
    match o {
        RequestOutcome::Accept
        | RequestOutcome::AcceptForSession
        | RequestOutcome::AcceptAlways => json!({"action": "accept"}),
        _ => json!({"action": "cancel"}),
    }
}

pub fn form_questions(raw: &Value, fallback_message: &str) -> Vec<ProjectedQuestion> {
    let Some(f) = form(raw) else {
        return Vec::new();
    };
    let Some(props) = f.get("properties").and_then(Value::as_object) else {
        return Vec::new();
    };
    if props.is_empty() {
        return Vec::new();
    }
    let required: std::collections::HashSet<&str> = f
        .get("required")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    props
        .iter()
        .map(|(key, field)| {
            let header = field
                .get("title")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(key.as_str())
                .to_owned();
            let question = field
                .get("description")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    if props.len() == 1 && !fallback_message.trim().is_empty() {
                        fallback_message.to_owned()
                    } else {
                        header.clone()
                    }
                });
            let mut opts: Vec<ProjectedOption> = options(field)
                .into_iter()
                .map(|(val, label)| {
                    let shown = if label.trim().is_empty() {
                        val.clone()
                    } else {
                        label
                    };
                    ProjectedOption {
                        label: shown.clone(),
                        description: shown,
                        value: Some(val),
                        preview: None,
                    }
                })
                .collect();
            if opts.is_empty() && field.get("type").and_then(Value::as_str) == Some("boolean") {
                for (val, label) in [("true", "Yes"), ("false", "No")] {
                    opts.push(ProjectedOption {
                        label: label.to_owned(),
                        description: label.to_owned(),
                        value: Some(val.to_owned()),
                        preview: None,
                    });
                }
            }
            let allow_custom_answer = opts.is_empty();
            let initial_answer = field.get("default").and_then(|v| match v {
                Value::String(s) => Some(s.clone()),
                Value::Bool(b) => Some(b.to_string()),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            });
            ProjectedQuestion {
                id: key.clone(),
                header,
                question,
                options: opts,
                multi_select: Some(false),
                allow_custom_answer: Some(allow_custom_answer),
                initial_answer,
                required: Some(required.contains(key.as_str())),
            }
        })
        .collect()
}

pub fn form_response(
    raw: &Value,
    o: RequestOutcome,
    answers: Option<&Map<String, Value>>,
) -> Value {
    let (RequestOutcome::Answered, Some(answers)) = (o, answers) else {
        return json!({"action": "cancel"});
    };
    let props = form(raw).and_then(|v| v.get("properties").and_then(Value::as_object));
    let mut content = Map::new();
    if let Some(props) = props {
        for (k, field) in props {
            if let Some(def) = field.get("default").filter(|v| !v.is_null()) {
                content.insert(k.clone(), def.clone());
            }
        }
    }
    for (k, val) in answers {
        let field_type = props
            .and_then(|p| p.get(k))
            .and_then(|f| f.get("type"))
            .and_then(Value::as_str);
        let coerced = match (field_type, val) {
            (Some("boolean"), Value::String(s)) => match s.trim().to_ascii_lowercase().as_str() {
                "true" | "yes" | "1" => Value::Bool(true),
                "false" | "no" | "0" => Value::Bool(false),
                _ => val.clone(),
            },
            (Some("integer"), Value::String(s)) => s
                .trim()
                .parse::<i64>()
                .map(Value::from)
                .unwrap_or_else(|_| val.clone()),
            (Some("number"), Value::String(s)) => s
                .trim()
                .parse::<f64>()
                .ok()
                .and_then(serde_json::Number::from_f64)
                .map(Value::Number)
                .unwrap_or_else(|| val.clone()),
            _ => val.clone(),
        };
        content.insert(k.clone(), coerced);
    }
    json!({"action": "accept", "content": Value::Object(content)})
}
