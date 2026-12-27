//! Muse CLI discovery and read-only model catalog, matching engine-helper's Muse probe.
use std::{collections::HashSet, time::Duration};

use goat2_contracts::{
    ModelCapabilities, ProviderOptionChoice, ProviderOptionDescriptor, ProviderProbeResult,
    ProviderUsageSnapshot, ServerProviderAuth, ServerProviderAuthStatus, ServerProviderModel,
    ServerProviderState,
};
use goat2_engine_api::agent_memory_limit::MemoryLimit;
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;

use super::launch::{MuseLaunch, ServeMode, spawn_and_initialize};
use super::usage::parse_subscription_usage;
use super::wire::MspClient;
use crate::process::{ChildProcess, Launch};

const VERSION_LIMIT: usize = 65536;

/// The provider of a launch that selects none.
const DEFAULT_PROVIDER: &str = "meta";
const CATALOG_TIMEOUT: Duration = Duration::from_secs(4);
const USAGE_TIMEOUT: Duration = Duration::from_secs(2);

/// The provider id a catalog routes to. Without a `--provider` in the launch only Meta's catalog counts;
/// with one, the catalog names the id that profile resolves to.
fn catalog_provider<'a>(catalog: &'a Value, launch: &MuseLaunch) -> Option<&'a str> {
    let id = catalog.get("providerId")?.as_str()?;
    let expected = launch.provider().is_some() || id == DEFAULT_PROVIDER;
    (expected && !id.trim().is_empty()).then_some(id)
}

/// The `providerId` a session of this launch starts and changes models with.
pub(crate) async fn resolve_provider(client: &MspClient, launch: &MuseLaunch) -> String {
    let Some(selected) = launch.provider() else {
        return DEFAULT_PROVIDER.to_string();
    };
    let catalog = client
        .request("model/list", Some(json!({})), CATALOG_TIMEOUT)
        .await
        .unwrap_or_default();
    catalog_provider(&catalog, launch)
        .unwrap_or(selected)
        .to_string()
}

pub(crate) async fn probe(launch: &MuseLaunch) -> ProviderProbeResult {
    probe_with_usage(launch, None).await.0
}

/// [probe], plus the account's last observed subscription usage when `instance_id` asks for it. None when
/// Muse has observed nothing or cannot say.
pub(crate) async fn probe_with_usage(
    launch: &MuseLaunch,
    instance_id: Option<&str>,
) -> (ProviderProbeResult, Option<ProviderUsageSnapshot>) {
    let mut usage = None;
    let result = probe_host(launch, instance_id, &mut usage).await;
    (result, usage)
}

async fn probe_host(
    launch: &MuseLaunch,
    instance_id: Option<&str>,
    usage: &mut Option<ProviderUsageSnapshot>,
) -> ProviderProbeResult {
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
            uses_gemini_api: None,
            uses_stored_gemini_key: None,
        },
        provider_sources: None,
        models: Vec::new(),
        slash_commands: None,
        skills: None,
        checked_at: goat2_engine_api::now_rfc3339(),
        catalog_freshness: None,
        catalog_fetched_at: None,
        message: None,
    };
    let mut command = launch.command(None, &["--version"]);
    goat2_engine_api::cli::scrub_probe_credentials(&mut command.env_set, &mut command.env_remove);
    let mut candidates = command.cli_candidates().peekable();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(16);
    let host = loop {
        let Some(program) = candidates.next() else {
            result.message = Some("Muse CLI was not found".into());
            return result;
        };
        command.program = program.clone();
        result.version = None;
        result.binary_path = program.to_str().map(str::to_owned);
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        result.version = match check_version(&command, remaining.min(Duration::from_secs(8))).await
        {
            Ok(version) => version,
            Err(error)
                if matches!(error, VersionError::NotFound | VersionError::Failed(_))
                    && candidates.peek().is_some() =>
            {
                continue;
            }
            Err(error) => {
                result.installed = !matches!(error, VersionError::NotFound);
                result.message = Some(match error {
                    VersionError::NotFound => "Muse CLI was not found".into(),
                    VersionError::Failed(Some(cause)) => {
                        format!("Muse CLI version check failed: {cause}")
                    }
                    _ => "Muse CLI version check failed".into(),
                });
                return result;
            }
        };
        result.installed = true;
        let mut pinned = launch.clone();
        pinned.binary = Some(program);
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match spawn_and_initialize(
            &pinned,
            ServeMode::ReadOnly {
                session_logging: false,
            },
            MemoryLimit::default(),
            remaining.min(Duration::from_secs(8)),
        )
        .await
        {
            Ok(host) => break host,
            Err(error) if error.can_try_next() && candidates.peek().is_some() => continue,
            Err(error) => {
                result.message = Some(match error.startup_cause() {
                    Some(cause) => format!("Muse SDK could not read the model catalog: {cause}"),
                    None => "Muse SDK could not read the model catalog".into(),
                });
                return result;
            }
        }
    };
    let catalog = host
        .client
        .request("model/list", Some(json!({})), CATALOG_TIMEOUT)
        .await;
    if let Some(instance_id) = instance_id
        && catalog.is_ok()
    {
        *usage = read_usage(&host.client, instance_id).await;
    }
    host.close().await;
    match catalog.ok().and_then(|value| models(&value, launch)) {
        Some(models) => {
            let live = !models.is_empty();
            result.status = if live {
                ServerProviderState::Ready
            } else {
                result.message = Some("Muse returned no models".into());
                ServerProviderState::Warning
            };
            result.catalog_freshness = live.then_some(goat2_contracts::CatalogFreshness::Live);
            result.catalog_fetched_at = live.then(|| result.checked_at.clone());
            result.models = models;
        }
        None => result.message = Some("Muse SDK could not read the model catalog".into()),
    }
    result
}

async fn read_usage(client: &MspClient, instance_id: &str) -> Option<ProviderUsageSnapshot> {
    let answer = client
        .request("usage/read", None, USAGE_TIMEOUT)
        .await
        .ok()?;
    let usage = parse_subscription_usage(answer.get("usage")?, instance_id)?;
    serde_json::from_value(usage).ok()
}

enum VersionError {
    NotFound,
    Authentication,
    Failed(Option<String>),
    Timeout,
}

async fn check_version(
    command: &Launch,
    timeout: Duration,
) -> Result<Option<String>, VersionError> {
    if timeout.is_zero() {
        return Err(VersionError::Timeout);
    }
    let mut child = ChildProcess::spawn(command).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            VersionError::NotFound
        } else {
            VersionError::Failed(None)
        }
    })?;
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
    let completed = tokio::time::timeout(timeout, run).await;
    child.shutdown().await;
    match completed {
        Ok(Ok((stdout, status))) if status.success() => Ok(version(&String::from_utf8_lossy(
            &stdout,
        ))
        .or_else(|| version(&child.stderr_tail()))),
        Err(_) => Err(VersionError::Timeout),
        _ if super::failure::failure_category(None, None, &child.stderr_tail())
            == Some(super::failure::FailureCategory::Auth) =>
        {
            Err(VersionError::Authentication)
        }
        _ => Err(VersionError::Failed(
            goat2_engine_api::cli::node_startup_cause(&child.stderr_tail()),
        )),
    }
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

fn models(catalog: &Value, launch: &MuseLaunch) -> Option<Vec<ServerProviderModel>> {
    let provider = catalog_provider(catalog, launch)?;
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
        if m.get("providerId").and_then(Value::as_str) != Some(provider) {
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
        let actual = serde_json::to_value(models(&input, &MuseLaunch::default()).unwrap()).unwrap();
        assert_eq!(
            actual,
            json!([{"slug":"muse-test-model","name":"Muse Test Model","isCustom":false,"isDefault":true,"capabilities":{"optionDescriptors":[{"type":"select","id":"reasoningEffort","label":"Reasoning","currentValue":"ultra","options":[{"id":"none","label":"None"},{"id":"ultra","label":"Ultra","isDefault":true,"description":"deep"}]}]}},{"slug":"plain","name":"Plain","isCustom":false,"isDefault":false,"capabilities":{"optionDescriptors":[{"type":"select","id":"reasoningEffort","label":"Reasoning","currentValue":"high","options":[{"id":"low","label":"Low"},{"id":"medium","label":"Medium"},{"id":"high","label":"High","isDefault":true},{"id":"xhigh","label":"Extra High"},{"id":"max","label":"Max"}]}]}}])
        );
        let other = json!({"providerId":"other","models":[]});
        assert!(models(&other, &MuseLaunch::default()).is_none());
        let launch = MuseLaunch {
            args: vec!["--provider=profile".into()],
            ..Default::default()
        };
        assert_eq!(models(&other, &launch), Some(Vec::new()));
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

#[cfg(all(test, unix))]
#[path = "cli_path_tests.rs"]
mod cli_path_tests;
