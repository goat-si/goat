//! Policy-evaluation checks, ported from azureDevOpsPullRequestJson.ts.
use super::super::v1_wire::Check;
use crate::forge::ForgeError;
use serde_json::Value;

fn text(v: Option<&Value>) -> Option<&str> {
    v.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

pub(super) fn decode(rows: &[Value], draft: bool) -> Result<Vec<Check>, ForgeError> {
    let mut checks = Vec::new();
    for row in rows {
        let status = row
            .get("status")
            .and_then(Value::as_str)
            .ok_or(ForgeError::Transport)?
            .trim()
            .to_ascii_lowercase();
        let config = row
            .get("configuration")
            .and_then(Value::as_object)
            .ok_or(ForgeError::Transport)?;
        let typ = config
            .get("type")
            .and_then(Value::as_object)
            .ok_or(ForgeError::Transport)?;
        let id = typ
            .get("id")
            .and_then(Value::as_str)
            .ok_or(ForgeError::Transport)?
            .to_ascii_lowercase();
        if id != "0609b952-1397-4640-95ec-e00a01b2c241"
            && id != "cbdc66da-9728-4af8-aada-9a5a32e4a226"
        {
            continue;
        }
        if config.get("isEnabled").and_then(Value::as_bool) == Some(false)
            || config.get("isDeleted").and_then(Value::as_bool) == Some(true)
        {
            continue;
        }
        let context = row.get("context");
        if draft
            && status == "queued"
            && context
                .and_then(|v| v.get("buildId"))
                .is_none_or(Value::is_null)
        {
            continue;
        }
        let settings = config.get("settings");
        let required = config.get("isBlocking").and_then(Value::as_bool) == Some(true);
        let expired = context
            .and_then(|v| v.get("isExpired"))
            .and_then(Value::as_bool)
            == Some(true);
        let manual = settings
            .and_then(|v| v.get("manualQueueOnly"))
            .and_then(Value::as_bool)
            == Some(true);
        let (result, description) = match status.as_str() {
            "approved" => ("success", None),
            "rejected" | "broken" => ("failure", None),
            "notapplicable" => ("skipped", None),
            "queued" if expired || manual => (
                if required {
                    "action-required"
                } else {
                    "skipped"
                },
                Some(
                    if expired {
                        "Expired. Queue it again on Azure DevOps."
                    } else {
                        "Queue it on Azure DevOps."
                    }
                    .to_owned(),
                ),
            ),
            _ => ("pending", None),
        };
        let name = [
            settings.and_then(|v| v.get("displayName")),
            settings.and_then(|v| v.get("defaultDisplayName")),
            context.and_then(|v| v.get("buildDefinitionName")),
            settings.and_then(|v| v.get("statusName")),
            typ.get("displayName"),
        ]
        .into_iter()
        .find_map(text)
        .unwrap_or("Policy");
        let url = config
            .get("url")
            .and_then(Value::as_str)
            .and_then(|url| url.split_once("/_apis/"))
            .and_then(|(base, _)| {
                context
                    .and_then(|v| v.get("buildId"))
                    .and_then(Value::as_i64)
                    .map(|id| format!("{base}/_build/results?buildId={id}"))
            });
        checks.push(Check {
            name: name.to_owned(),
            status: result.to_owned(),
            description,
            url,
            required: Some(required),
            placeholder: None,
        });
    }
    checks.sort_by_key(|c| c.status != "failure" && c.status != "cancelled");
    Ok(checks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn queued_manual_checks_fail_closed() {
        let row = json!({"status":"queued","configuration":{"type":{"id":"0609b952-1397-4640-95ec-e00a01b2c241"},"isBlocking":true,"settings":{"manualQueueOnly":true}}});
        assert_eq!(
            decode(std::slice::from_ref(&row), false).unwrap()[0].status,
            "action-required"
        );
        assert!(decode(&[row], true).unwrap().is_empty());
        assert!(decode(&[json!({"status":"approved"})], false).is_err());
    }
}
