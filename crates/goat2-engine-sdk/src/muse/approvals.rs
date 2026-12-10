//! Muse approval formatting and choice selection.
#![allow(dead_code)] // Consumed by the native session in the next slice.

use super::screen_approval::{self, FormattedApproval};
use serde_json::Value;

/// Port of `engines/muse/index.ts:678-731`.
pub(crate) fn format_approval(p: &Value, id: &str) -> FormattedApproval {
    let subject = &p["subject"];
    let call_id = p["toolCallId"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(id);
    let server = subject["serverName"]
        .as_str()
        .or_else(|| subject["server"].as_str())
        .unwrap_or("")
        .trim();
    let tool = subject["toolName"]
        .as_str()
        .or_else(|| subject["tool"].as_str())
        .unwrap_or("")
        .trim();
    let qualified = if server.eq_ignore_ascii_case("goat") && !tool.is_empty() {
        Some(format!("mcp__goat__{tool}"))
    } else {
        None
    };
    let candidates: Vec<&str> = [
        p["toolName"].as_str(),
        subject["toolName"].as_str(),
        subject["target"].as_str(),
        qualified.as_deref(),
    ]
    .into_iter()
    .flatten()
    .collect();
    let inputs = [
        &subject["input"],
        &subject["arguments"],
        &subject["args"],
        &p["input"],
        &p["arguments"],
        &p["args"],
        subject,
    ];
    let patterns: Vec<&str> = subject["target"].as_str().into_iter().collect();
    if let Some(kind) =
        screen_approval::detect_goat_screen_call(&candidates, &inputs, &patterns, None)
    {
        return screen_approval::format_goat_screen_approval(kind, call_id);
    }
    let non_cacheable = screen_approval::is_non_cacheable_goat_approval(&candidates, None);
    for candidate in &candidates {
        let Some(goat_tool) = screen_approval::extract_goat_tool_name(candidate, None) else {
            continue;
        };
        let clean_tool = screen_approval::sanitize_approval_part(goat_tool);
        let target = if goat_tool.eq_ignore_ascii_case("goat_call") {
            inputs
                .iter()
                .find_map(|v| screen_approval::extract_goat_call_target(v, 0))
        } else {
            None
        };
        let label = match target {
            Some(t) => format!(
                "goat.{clean_tool} ({})",
                screen_approval::sanitize_approval_part(&t)
            ),
            None => format!("goat.{clean_tool}"),
        };
        let prompt = p["toolName"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                subject["toolName"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
            })
            .unwrap_or(&label)
            .to_owned();
        let clean_id = screen_approval::sanitize_approval_part(call_id);
        return FormattedApproval {
            summary: prompt.clone(),
            prompt,
            reason: Some(if clean_id.is_empty() {
                format!("Tool: {label}")
            } else {
                format!("Tool: {label}; call {clean_id}")
            }),
            is_screen: false,
            non_cacheable,
        };
    }
    let prompt = ["command", "path", "host", "target"]
        .into_iter()
        .find_map(|k| subject[k].as_str())
        .or_else(|| p["toolName"].as_str())
        .unwrap_or("Muse requests permission")
        .to_owned();
    FormattedApproval {
        summary: prompt.clone(),
        prompt,
        reason: None,
        is_screen: false,
        non_cacheable,
    }
}

fn rank(choice: &Value) -> u8 {
    match choice["scope"].as_str() {
        Some("once") => 0,
        Some("session") => 2,
        _ => 4,
    }
}

/// Port of the approval selection in `engines/muse/index.ts:642-649`.
pub(crate) fn choose_approval_choice(
    available_choices: &Value,
    outcome: &str,
    is_screen_or_non_cacheable: bool,
) -> Option<String> {
    let effective =
        if is_screen_or_non_cacheable && matches!(outcome, "acceptForSession" | "acceptAlways") {
            "accept"
        } else {
            outcome
        };
    available_choices
        .as_array()?
        .iter()
        .filter(|choice| {
            let decision = choice["decision"].as_str().unwrap_or("");
            let matches_decision = match effective {
                "accept" => decision == "approved",
                "acceptForSession" => {
                    matches!(decision, "approvedForSession" | "approvedPolicyAmendment")
                }
                "acceptAlways" => decision == "approvedPolicyAmendment",
                "decline" => matches!(decision, "denied" | "deniedPolicyAmendment" | "abort"),
                "cancel" => decision == "abort",
                _ => false,
            };
            matches_decision
                && (decision != "approvedPolicyAmendment"
                    || choice["scope"].as_str()
                        == Some(if effective == "acceptForSession" {
                            "session"
                        } else {
                            "localPersistent"
                        }))
        })
        .min_by_key(|c| rank(c))
        .and_then(|c| c["choiceId"].as_str())
        .map(str::to_owned)
}

/// Port of workflow child acceptance in `engines/muse/index.ts:460-463`.
pub(crate) fn child_accept_choice(available_choices: &Value) -> Option<String> {
    available_choices
        .as_array()?
        .iter()
        .filter(|c| c["decision"].as_str() == Some("approved"))
        .min_by_key(|c| rank(c))
        .and_then(|c| c["choiceId"].as_str())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn formats_muse_screen_and_ordinary_approvals() {
        let p = json!({"toolCallId":"muse-call-1","toolName":"mcp__goat__goat_screen_run","subject":{"command":"SOURCE_CANARY","input":{"code":"SOURCE_CANARY","invocationToken":"TOKEN_CANARY"}}});
        let f = format_approval(&p, "a1");
        assert!(f.is_screen && f.non_cacheable);
        assert_eq!(f.prompt, "Screen tool");
        assert_eq!(
            f.reason.as_deref(),
            Some("Tool: goat.goat_screen_run; call muse-call-1")
        );
        let via = format_approval(
            &json!({"toolName":"goat_call","subject":{"target":"screen.run"}}),
            "a2",
        );
        assert_eq!(
            via.reason.as_deref(),
            Some("Tool: goat.goat_call (screen.run); call a2")
        );
        let harmless = format_approval(
            &json!({"toolName":"mcp__goat__goat_call","subject":{"input":{"path":"thread.read"}}}),
            "a2b",
        );
        assert!(!harmless.is_screen && harmless.non_cacheable);
        let other = format_approval(
            &json!({"toolName":"mcp__goat__thread_send","subject":{"target":"mcp__goat__thread_send"}}),
            "a3",
        );
        assert_eq!(
            other.reason.as_deref(),
            Some("Tool: goat.thread_send; call a3")
        );
        let shell = format_approval(
            &json!({"subject":{"kind":"shell","command":"git status"}}),
            "a4",
        );
        assert_eq!(shell.prompt, "git status");
        assert_eq!(shell.reason, None);
    }
    #[test]
    fn choice_order_and_non_cacheable_downgrade() {
        let choices = json!([{ "decision":"approvedForSession", "scope":"session", "choiceId":"session" }, { "decision":"approved", "scope":"once", "choiceId":"once" }]);
        assert_eq!(
            choose_approval_choice(&choices, "acceptForSession", false).as_deref(),
            Some("session")
        );
        assert_eq!(
            choose_approval_choice(&choices, "acceptForSession", true).as_deref(),
            Some("once")
        );
        assert_eq!(child_accept_choice(&choices).as_deref(), Some("once"));
    }
}

/// GOAT-generated question and option handles, with the original Muse values kept privately.
#[derive(Debug, Clone)]
pub(crate) struct ShownQuestion {
    pub handle: String,
    pub native: Value,
    pub options: Vec<(String, Value)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AnswerInvalid;

/// Subject mapping in `engines/muse/index.ts:511`.
pub(crate) fn request_kind_for(subject: &Value) -> &'static str {
    match subject["kind"].as_str() {
        Some("shell") => "command",
        Some("fileAccess") if subject["access"].as_str() == Some("read") => "file-read",
        Some("fileAccess") => "file-change",
        _ => "permission",
    }
}

/// Question answer mapping and validation from `engines/muse/index.ts:651-664`.
pub(crate) fn question_answers(
    shown: &[ShownQuestion],
    answer: &goat2_engine_api::RequestAnswer,
) -> Result<Value, AnswerInvalid> {
    let mut result = Vec::new();
    for q in shown {
        let native_id = q.native["id"].as_str().ok_or(AnswerInvalid)?;
        let raw = answer.answers.as_ref().and_then(|answers| {
            answers
                .get(&q.handle)
                .filter(|v| !v.is_null())
                .or_else(|| answers.get(native_id).filter(|v| !v.is_null()))
        });
        let mut values: Vec<String> = match raw {
            Some(Value::String(v)) => vec![v.clone()],
            Some(Value::Array(a)) => {
                let mut dedup = Vec::new();
                for v in a.iter().filter_map(Value::as_str) {
                    if !dedup.iter().any(|s| s == v) {
                        dedup.push(v.to_owned());
                    }
                }
                dedup
            }
            Some(_) => Vec::new(),
            None => answer.text.clone().into_iter().collect(),
        };
        for v in &mut values {
            if let Some((_, native)) = q.options.iter().find(|(handle, _)| handle == v)
                && let Some(label) = native["label"].as_str()
            {
                *v = label.to_owned();
            }
        }
        let native_options = q.native["options"].as_array();
        let selected: Vec<String> = values
            .iter()
            .filter(|v| {
                native_options.is_some_and(|options| {
                    options
                        .iter()
                        .any(|o| o["label"].as_str() == Some(v.as_str()))
                })
            })
            .cloned()
            .collect();
        let free = values
            .iter()
            .filter(|v| !selected.contains(v))
            .cloned()
            .collect::<Vec<_>>()
            .join("\n");
        let mode = q.native["selection"]["mode"].as_str();
        let min = q.native["selection"]["minSelections"].as_u64().unwrap_or(0);
        let max = q.native["selection"]["maxSelections"]
            .as_u64()
            .unwrap_or(u64::MAX);
        if (selected.is_empty() && free.is_empty())
            || free.encode_utf16().count() > 500
            || (mode == Some("single") && selected.len() > 1)
            || (!selected.is_empty()
                && ((selected.len() as u64) < min || selected.len() as u64 > max))
        {
            return Err(AnswerInvalid);
        }
        let mut output = serde_json::Map::new();
        output.insert("questionId".into(), Value::String(native_id.into()));
        if !selected.is_empty() {
            if mode == Some("single") {
                output.insert("selectedLabel".into(), Value::String(selected[0].clone()));
            } else {
                output.insert("selectedLabels".into(), serde_json::json!(selected));
            }
        }
        if !free.is_empty() {
            output.insert(
                if selected.is_empty() {
                    "freeText"
                } else {
                    "note"
                }
                .into(),
                Value::String(free),
            );
        }
        result.push(Value::Object(output));
    }
    Ok(Value::Array(result))
}

/// Approval request item from `engines/muse/index.ts:502-524`.
pub(crate) fn approval_request_item(
    turn_id: &str,
    key: &str,
    native_id: &str,
    now: &str,
    formatted: &FormattedApproval,
    kind: &str,
    runless: bool,
) -> Value {
    let mut body =
        serde_json::json!({"requestId":key,"requestKind":kind,"prompt":formatted.prompt});
    if let (Some(reason), Some(fields)) = (&formatted.reason, body.as_object_mut()) {
        fields.insert("reason".into(), Value::String(reason.clone()));
    }
    let mut value = super::items::item(
        turn_id,
        &format!("request:{key}"),
        Some(native_id),
        now,
        "waiting",
        Value::Null,
        "approval_request",
        body,
    );
    if runless {
        value["providerTurnId"] = Value::Null;
    }
    value
}

/// Question handles and request item from `engines/muse/index.ts:499-529`.
pub(crate) fn question_request_item(
    turn_id: &str,
    key: &str,
    native_id: &str,
    now: &str,
    questions: &Value,
    runless: bool,
    mint: &mut impl FnMut() -> String,
) -> (Value, Vec<ShownQuestion>) {
    let shown: Vec<_> = questions
        .as_array()
        .into_iter()
        .flatten()
        .map(|q| ShownQuestion {
            handle: mint(),
            native: q.clone(),
            options: q["options"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|o| (mint(), o.clone()))
                .collect(),
        })
        .collect();
    let display: Vec<_> = shown.iter().map(|q| serde_json::json!({"id":q.handle,"header":q.native["header"].as_str().filter(|s| !s.is_empty()).unwrap_or("Question"),"question":q.native["question"],"options":q.options.iter().map(|(h,o)| serde_json::json!({"label":o["label"],"description":o["description"].as_str().filter(|s| !s.is_empty()).unwrap_or_else(||o["label"].as_str().unwrap_or("")),"value":h})).collect::<Vec<_>>(),"multiSelect":q.native["selection"]["mode"] == "multiple","allowCustomAnswer":true,"required":true})).collect();
    let mut value = super::items::item(
        turn_id,
        &format!("request:{key}"),
        Some(native_id),
        now,
        "waiting",
        Value::Null,
        "user_input_request",
        serde_json::json!({"requestId":key,"questions":display}),
    );
    if runless {
        value["providerTurnId"] = Value::Null;
    }
    (value, shown)
}

#[cfg(test)]
mod answer_tests {
    use super::*;
    use goat2_contracts::RequestOutcome;
    use serde_json::json;
    fn answer(raw: Value) -> goat2_engine_api::RequestAnswer {
        goat2_engine_api::RequestAnswer {
            outcome: RequestOutcome::Answered,
            text: None,
            answers: json!({"shown":raw}).as_object().cloned(),
        }
    }
    #[test]
    fn handles_map_to_labels_with_notes_and_validate_utf16() {
        let q = ShownQuestion {
            handle: "shown".into(),
            native: json!({"id":"native","options":[{"label":"Yes"},{"label":"No"}],"selection":{"mode":"single"}}),
            options: vec![
                ("h1".into(), json!({"label":"Yes"})),
                ("h2".into(), json!({"label":"No"})),
            ],
        };
        assert_eq!(
            question_answers(std::slice::from_ref(&q), &answer(json!(["h1", "note"]))),
            Ok(json!([{"questionId":"native","selectedLabel":"Yes","note":"note"}]))
        );
        assert_eq!(
            question_answers(std::slice::from_ref(&q), &answer(json!(["h1", "h2"]))),
            Err(AnswerInvalid)
        );
        assert_eq!(
            question_answers(std::slice::from_ref(&q), &answer(json!("😀".repeat(251)))),
            Err(AnswerInvalid)
        );
        assert_eq!(
            question_answers(&[q], &answer(json!("😀".repeat(250)))),
            Ok(json!([{"questionId":"native","freeText":"😀".repeat(250)}]))
        );
    }
}
