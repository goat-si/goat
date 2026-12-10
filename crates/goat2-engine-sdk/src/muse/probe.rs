//! Muse CLI discovery and read-only model catalog, matching engine-helper's Muse probe.
use std::{collections::HashSet, time::Duration};

use goat2_contracts::{
    ModelCapabilities, ProviderOptionChoice, ProviderOptionDescriptor, ProviderProbeResult,
    ServerProviderAuth, ServerProviderAuthStatus, ServerProviderModel, ServerProviderState,
};
use goat2_engine_api::agent_memory_limit::MemoryLimit;
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;

use super::launch::{MuseLaunch, ServeMode, spawn_and_initialize};
use crate::process::ChildProcess;

const VERSION_LIMIT: usize = 65536;

pub(crate) async fn probe(launch: &MuseLaunch) -> ProviderProbeResult {
    let mut result = ProviderProbeResult {
        installed: false,
        version: None,
        installed_version: None,
        cli: None,
        binary_path: None,
        status: ServerProviderState::Error,
        auth: ServerProviderAuth {
            status: ServerProviderAuthStatus::Unknown,
            auth_type: None,
            label: None,
            email: None,
            action: None,
            can_logout: None,
            subscription_sharing: None,
            profile_id: None,
            workspace_id: None,
            endpoint: None,
            login_state: None,
            source: None,
            plan_tier: None,
            plan_required: None,
            expired: None,
        },
        models: Vec::new(),
        slash_commands: None,
        skills: None,
        checked_at: goat2_engine_api::now_rfc3339(),
        catalog_freshness: None,
        catalog_fetched_at: None,
        message: None,
    };
    let mut child = match ChildProcess::spawn(&launch.command(None, &["--version"])) {
        Ok(child) => child,
        Err(error) => {
            result.installed = error.kind() != std::io::ErrorKind::NotFound;
            result.message = Some(
                if result.installed {
                    "Muse CLI version check failed"
                } else {
                    "Muse CLI was not found"
                }
                .into(),
            );
            return result;
        }
    };
    result.installed = true;
    drop(child.take_stdin());
    let stdout = child.take_stdout();
    let run = async {
        let read = async {
            let mut output = Vec::new();
            if let Some(mut stdout) = stdout {
                let mut buf = [0u8; 4096];
                loop {
                    let n = stdout.read(&mut buf).await?;
                    if n == 0 {
                        break;
                    }
                    if output.len() + n > VERSION_LIMIT {
                        return Err(std::io::Error::other("version output too large"));
                    }
                    output.extend_from_slice(&buf[..n]);
                }
            }
            Ok::<_, std::io::Error>(output)
        };
        let (out, status) = tokio::join!(read, child.wait());
        Ok::<_, std::io::Error>((out?, status?))
    };
    let completed = tokio::time::timeout(Duration::from_secs(8), run).await;
    child.shutdown().await;
    let (stdout, status) = match completed {
        Ok(Ok(pair)) if pair.1.success() => pair,
        _ => {
            result.message = Some("Muse CLI version check failed".into());
            return result;
        }
    };
    let _ = status;
    result.version =
        version(&String::from_utf8_lossy(&stdout)).or_else(|| version(&child.stderr_tail()));
    let host = match spawn_and_initialize(
        launch,
        ServeMode::ReadOnly {
            session_logging: false,
        },
        MemoryLimit::default(),
        Duration::from_secs(8),
    )
    .await
    {
        Ok(host) => host,
        Err(_) => {
            result.message = Some("Muse SDK could not read the model catalog".into());
            return result;
        }
    };
    let catalog = host
        .client
        .request("model/list", Some(json!({})), Duration::from_secs(4))
        .await;
    host.close().await;
    match catalog.ok().and_then(|value| models(&value)) {
        Some(models) => {
            result.status = if models.is_empty() {
                result.message = Some("Muse returned no models".into());
                ServerProviderState::Warning
            } else {
                ServerProviderState::Ready
            };
            result.models = models;
        }
        None => result.message = Some("Muse SDK could not read the model catalog".into()),
    }
    result
}

fn version(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    for start in 0..bytes.len() {
        if !bytes[start].is_ascii_digit() {
            continue;
        }
        let mut i = start;
        let mut valid = true;
        for part in 0..3 {
            let begin = i;
            while bytes.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
            if i == begin {
                valid = false;
                break;
            }
            if part < 2 {
                if bytes.get(i) != Some(&b'.') {
                    valid = false;
                    break;
                }
                i += 1;
            }
        }
        if !valid {
            continue;
        }
        if matches!(bytes.get(i), Some(b'-' | b'+'))
            && bytes
                .get(i + 1)
                .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-'))
        {
            i += 1;
            while bytes
                .get(i)
                .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-'))
            {
                i += 1;
            }
        }
        return text.get(start..i).map(str::to_owned);
    }
    None
}

/// index.ts probe: `label.replaceAll("-", " ").replace(/\b[a-z]/g, upper)`: a lowercase ASCII letter at a
/// word start (JS `\b`: the previous character is not one of [A-Za-z0-9_]) becomes uppercase.
fn title_case(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut previous_word = false;
    for c in text.chars() {
        if c.is_ascii_lowercase() && !previous_word {
            out.push(c.to_ascii_uppercase());
        } else {
            out.push(c);
        }
        previous_word = c.is_ascii_alphanumeric() || c == '_';
    }
    out
}

fn models(catalog: &Value) -> Option<Vec<ServerProviderModel>> {
    if catalog.get("providerId")?.as_str()? != "meta" {
        return None;
    }
    let entries = catalog.get("models")?.as_array()?;
    let mut seen = HashSet::new();
    let labels = [
        ("none", "None"),
        ("minimal", "Minimal"),
        ("low", "Low"),
        ("medium", "Medium"),
        ("high", "High"),
        ("xhigh", "Extra High"),
        ("max", "Max"),
        ("ultra", "Ultra"),
    ];
    let mut models = Vec::new();
    for m in entries {
        if m.get("providerId").and_then(Value::as_str) != Some("meta") {
            continue;
        }
        let Some(id) = m.get("modelId").and_then(Value::as_str) else {
            continue;
        };
        if !seen.insert(id.to_string()) {
            continue;
        }
        let label = m
            .get("displayLabel")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(id);
        let name = if label == id && label.starts_with("muse-") {
            title_case(&label.replace('-', " "))
        } else {
            label.to_string()
        };
        let variants = m.get("variants").and_then(Value::as_array);
        let efforts: Vec<&str> = match variants {
            Some(v) => v
                .iter()
                .filter_map(Value::as_str)
                .filter(|s| labels.iter().any(|(id, _)| id == s))
                .collect(),
            None => vec!["low", "medium", "high", "xhigh", "max"],
        };
        let default = m
            .get("defaultReasoningEffort")
            .and_then(Value::as_str)
            .filter(|s| efforts.contains(s))
            .or_else(|| {
                if variants.is_some() {
                    efforts.first().copied()
                } else {
                    Some("high")
                }
            });
        let options = efforts
            .iter()
            .map(|effort| ProviderOptionChoice {
                id: (*effort).into(),
                label: labels
                    .iter()
                    .find(|(id, _)| id == effort)
                    .map(|(_, label)| *label)
                    .unwrap_or("")
                    .into(),
                description: m
                    .get("reasoningEffortVariants")
                    .and_then(Value::as_array)
                    .and_then(|v| {
                        v.iter()
                            .find(|v| v.get("tier").and_then(Value::as_str) == Some(effort))
                    })
                    .and_then(|v| v.get("description"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                is_default: (*effort == default.unwrap_or("")).then_some(true),
            })
            .collect();
        let descriptors = default
            .map(|d| {
                vec![ProviderOptionDescriptor::Select {
                    id: "reasoningEffort".into(),
                    label: "Reasoning".into(),
                    description: None,
                    options,
                    current_value: Some(d.into()),
                    prompt_injected_values: None,
                    role: None,
                }]
            })
            .unwrap_or_default();
        models.push(ServerProviderModel {
            slug: id.into(),
            name,
            short_name: None,
            sub_provider: None,
            aliases: None,
            badge: None,
            is_custom: false,
            is_default: Some(m.get("isDefault").and_then(Value::as_bool) == Some(true)),
            is_legacy: None,
            supports_text_generation: None,
            capabilities: Some(ModelCapabilities {
                option_descriptors: Some(descriptors),
                ..ModelCapabilities::default()
            }),
        });
    }
    Some(models)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_matches_helper_rules() {
        let input = json!({"providerId":"meta", "models":[{"providerId":"meta","modelId":"muse-test-model","isDefault":true,"variants":["none","bad","ultra"],"defaultReasoningEffort":"ultra","reasoningEffortVariants":[{"tier":"ultra","description":"deep"}]},{"providerId":"meta","modelId":"muse-test-model"},{"providerId":"other","modelId":"ignored"},{"providerId":"meta","modelId":"plain","displayLabel":" Plain "}]});
        let actual = serde_json::to_value(models(&input).unwrap()).unwrap();
        assert_eq!(
            actual,
            json!([{"slug":"muse-test-model","name":"Muse Test Model","isCustom":false,"isDefault":true,"capabilities":{"optionDescriptors":[{"type":"select","id":"reasoningEffort","label":"Reasoning","currentValue":"ultra","options":[{"id":"none","label":"None"},{"id":"ultra","label":"Ultra","isDefault":true,"description":"deep"}]}]}},{"slug":"plain","name":"Plain","isCustom":false,"isDefault":false,"capabilities":{"optionDescriptors":[{"type":"select","id":"reasoningEffort","label":"Reasoning","currentValue":"high","options":[{"id":"low","label":"Low"},{"id":"medium","label":"Medium"},{"id":"high","label":"High","isDefault":true},{"id":"xhigh","label":"Extra High"},{"id":"max","label":"Max"}]}]}}])
        );
        assert!(models(&json!({"providerId":"other","models":[]})).is_none());
    }
    #[test]
    fn title_case_follows_the_js_word_boundary() {
        assert_eq!(title_case("muse spark.v2 é-x"), "Muse Spark.V2 é-X");
        assert_eq!(title_case("muse 4o_mini"), "Muse 4o_mini");
    }
    #[test]
    fn version_scan_matches_muse_pattern() {
        assert_eq!(version("muse v1.4.6-beta+build"), Some("1.4.6-beta".into()));
        assert_eq!(version("unknown"), None);
    }
    #[tokio::test]
    async fn missing_cli_is_reported() {
        let launch = MuseLaunch {
            binary: Some("/nonexistent/goat2-muse-missing".into()),
            ..Default::default()
        };
        let result = probe(&launch).await;
        assert!(!result.installed);
        assert_eq!(result.message.as_deref(), Some("Muse CLI was not found"));
        assert_eq!(result.status, ServerProviderState::Error);
    }
    #[tokio::test]
    async fn probe_fake_catalog_cases() {
        let executable = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join(if cfg!(windows) {
                "goat2-fake-muse.exe"
            } else {
                "goat2-fake-muse"
            });
        let dir = std::env::temp_dir().join(format!("muse-probe-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let scenario = dir.join("scenario.json");
        let launch = MuseLaunch {
            binary: Some(executable),
            env: vec![(
                "GOAT2_FAKE_MUSE_SCENARIO".into(),
                scenario.to_string_lossy().into_owned(),
            )],
            ..Default::default()
        };
        for (script, expected, message) in [
            (
                json!({"models":{"providerId":"meta","models":[{"providerId":"meta","modelId":"muse-a"}]}}),
                ServerProviderState::Ready,
                None,
            ),
            (
                json!({"models":{"providerId":"meta","models":[]}}),
                ServerProviderState::Warning,
                Some("Muse returned no models"),
            ),
            (
                json!({"models":{"providerId":"wrong","models":[]}}),
                ServerProviderState::Error,
                Some("Muse SDK could not read the model catalog"),
            ),
            (
                json!({"versionFailure":true}),
                ServerProviderState::Error,
                Some("Muse CLI version check failed"),
            ),
        ] {
            std::fs::write(&scenario, script.to_string()).unwrap();
            let actual = probe(&launch).await;
            assert_eq!(actual.status, expected);
            assert_eq!(actual.message.as_deref(), message);
            assert!(actual.installed);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
