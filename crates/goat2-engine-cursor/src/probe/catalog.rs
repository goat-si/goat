//! Cursor's parameterized model catalog, read over `cursor-agent acp` without a session.
//!
//! `initialize` with `_meta.parameterizedModelPicker`, then `cursor/list_available_models`, answers
//! `{models: [{value, name, configOptions}]}` (cursor-agent 2026.12.23). Each option is an ACP
//! `select` with the model's own parameter id, on/off ones with the values `"true"` and `"false"`.
//! They become GOAT's option ids: `reasoning`, `fastMode`, `thinking` and `contextWindow`. A session
//! write has to translate back, and to send the reasoning value the live session lists (GOAT says
//! `xhigh` where some models say `extra-high`).

use std::collections::HashSet;
use std::time::Duration;

use goat2_contracts::{
    ModelCapabilities, ProviderOptionChoice, ProviderOptionDescriptor, ProviderOptionRole,
    ServerProviderModel,
};
use goat2_engine_sdk::process::{ChildProcess, Launch};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{ChildStdin, ChildStdout};

/// The most the server may print before its catalog is complete.
const MAX_OUTPUT: u64 = 4 * 1024 * 1024;
const MAX_MODELS: usize = 512;
const MAX_CHOICES: usize = 64;
const MAX_TEXT: usize = 256;
const MAX_DESCRIPTION: usize = 1024;

/// The models `launch` (an ACP server command) lists, or none when it does not support the
/// request, refuses it, or takes longer than `timeout`. A catalog in which no model has an option
/// is none too: the CLI's text listing says as much, and also marks the default model.
pub(super) async fn discover(launch: &Launch, timeout: Duration) -> Vec<ServerProviderModel> {
    let Ok(mut child) = ChildProcess::spawn(launch) else {
        return Vec::new();
    };
    let models = match (child.take_stdin(), child.take_stdout()) {
        (Some(stdin), Some(stdout)) => tokio::time::timeout(timeout, request(stdin, stdout))
            .await
            .ok()
            .flatten(),
        _ => None,
    };
    // The server keeps running after its stdin closes, so it is told to stop.
    child.terminate_group().await;
    models
        .as_ref()
        .map(parse)
        .filter(|models| models.iter().any(has_options))
        .unwrap_or_default()
}

fn has_options(model: &ServerProviderModel) -> bool {
    model
        .capabilities
        .as_ref()
        .and_then(|capabilities| capabilities.option_descriptors.as_ref())
        .is_some_and(|options| !options.is_empty())
}

async fn request(mut stdin: ChildStdin, stdout: ChildStdout) -> Option<Value> {
    let mut lines = BufReader::new(stdout.take(MAX_OUTPUT)).lines();
    let initialize = json!({
        "protocolVersion": 1,
        "clientCapabilities": {"_meta": {"parameterizedModelPicker": true}},
        "clientInfo": {"name": "goat", "version": env!("CARGO_PKG_VERSION")},
    });
    call(&mut stdin, &mut lines, 1, "initialize", initialize).await?;
    call(
        &mut stdin,
        &mut lines,
        2,
        "cursor/list_available_models",
        json!({}),
    )
    .await
}

/// One JSON-RPC request and its result. Other lines (log text, notifications) are passed over.
async fn call(
    stdin: &mut ChildStdin,
    lines: &mut Lines<BufReader<tokio::io::Take<ChildStdout>>>,
    id: u64,
    method: &str,
    params: Value,
) -> Option<Value> {
    let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
    stdin
        .write_all(format!("{message}\n").as_bytes())
        .await
        .ok()?;
    stdin.flush().await.ok()?;
    while let Some(line) = lines.next_line().await.ok()? {
        let Ok(mut message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if message["id"] == json!(id) && message.get("method").is_none() {
            return message.get_mut("result").map(Value::take);
        }
    }
    None
}

fn text(value: &Value, key: &str, max: usize) -> Option<String> {
    let text = value.get(key)?.as_str()?.trim();
    (!text.is_empty()).then(|| text.chars().take(max).collect())
}

/// An id is used as it is or not at all: a shortened one would name something else.
fn id(value: &Value, key: &str) -> Option<String> {
    let id = value.get(key)?.as_str()?.trim();
    (!id.is_empty()
        && id.len() <= MAX_TEXT
        && !id.chars().any(|c| c.is_whitespace() || c.is_control()))
    .then(|| id.to_owned())
}

/// The models of a `cursor/list_available_models` result, in Cursor's order.
fn parse(result: &Value) -> Vec<ServerProviderModel> {
    let mut seen = HashSet::new();
    result
        .get("models")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|model| {
            let slug = id(model, "value")?;
            seen.insert(slug.clone()).then(|| {
                let descriptors = descriptors(model);
                // Cursor's own name for "Auto", which GOAT also leaves to the agent. Its text
                // listing (and so a saved selection) calls it `auto`.
                let auto = slug == "default";
                ServerProviderModel {
                    name: text(model, "name", MAX_TEXT).unwrap_or_else(|| slug.clone()),
                    slug,
                    short_name: None,
                    sub_provider: None,
                    aliases: auto.then(|| vec!["auto".to_owned()]),
                    badge: None,
                    is_custom: false,
                    is_default: auto.then_some(true),
                    is_legacy: None,
                    supports_text_generation: None,
                    capabilities: Some(ModelCapabilities {
                        option_descriptors: Some(descriptors),
                        ..ModelCapabilities::default()
                    }),
                }
            })
        })
        .take(MAX_MODELS)
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Role {
    Reasoning,
    Thinking,
    Fast,
    Context,
}

impl Role {
    /// What an option controls, by its id and then its ACP category. An on/off "thinking" option
    /// is a switch, one with levels is the reasoning effort.
    fn of(option: &Value, on_off: bool) -> Option<Self> {
        let id = option.get("id")?.as_str()?.trim().to_ascii_lowercase();
        let by_kind = |on_off| {
            if on_off {
                Self::Thinking
            } else {
                Self::Reasoning
            }
        };
        match id.as_str() {
            "fast" | "fastmode" | "fast_mode" => on_off.then_some(Self::Fast),
            "context" | "contextwindow" | "context_window" => (!on_off).then_some(Self::Context),
            "thinking" | "reasoning" | "effort" | "thought_level" => Some(by_kind(on_off)),
            _ => (option.get("category").and_then(Value::as_str) == Some("thought_level"))
                .then(|| by_kind(on_off)),
        }
    }
}

fn descriptors(model: &Value) -> Vec<ProviderOptionDescriptor> {
    let mut seen = HashSet::new();
    model
        .get("configOptions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|option| {
            let switch = switch_value(option);
            let role = Role::of(option, switch.is_some())?;
            if seen.contains(&role) {
                return None;
            }
            let descriptor = match (role, switch) {
                (Role::Fast, Some(on)) => boolean("fastMode", "Fast Mode", option, on),
                (Role::Thinking, Some(on)) => boolean("thinking", "Thinking", option, on),
                (Role::Reasoning, None) => select("reasoning", "Reasoning", option, true)?,
                (Role::Context, None) => select("contextWindow", "Context Window", option, false)?,
                _ => return None,
            };
            seen.insert(role);
            Some(descriptor)
        })
        .collect()
}

/// The current value of an on/off option: ACP's `boolean`, or a select of just `true` and
/// `false`. The outer None is an option with other values.
fn switch_value(option: &Value) -> Option<Option<bool>> {
    if option.get("type").and_then(Value::as_str) == Some("boolean") {
        return Some(option.get("currentValue").and_then(Value::as_bool));
    }
    let options = option.get("options")?.as_array()?;
    let on_off = |choice: &Value| {
        matches!(
            choice.get("value").and_then(Value::as_str),
            Some("true" | "false")
        )
    };
    (!options.is_empty() && options.iter().all(on_off)).then(|| {
        option
            .get("currentValue")
            .and_then(Value::as_str)
            .and_then(|value| value.parse().ok())
    })
}

fn boolean(
    id: &str,
    label: &str,
    option: &Value,
    current_value: Option<bool>,
) -> ProviderOptionDescriptor {
    ProviderOptionDescriptor::Boolean {
        id: id.to_owned(),
        label: label.to_owned(),
        description: text(option, "description", MAX_DESCRIPTION),
        current_value,
    }
}

/// GOAT's name of a reasoning level: Cursor spells the same one `xhigh` or `extra-high`, by model.
fn reasoning_level(value: String) -> String {
    match value.to_ascii_lowercase().replace('_', "-").as_str() {
        "extra-high" | "x-high" | "xhigh" => "xhigh".to_owned(),
        _ => value,
    }
}

fn select(
    descriptor_id: &str,
    label: &str,
    option: &Value,
    reasoning: bool,
) -> Option<ProviderOptionDescriptor> {
    let value_of = |value: &Value, key: &str| {
        id(value, key).map(|value| {
            if reasoning {
                reasoning_level(value)
            } else {
                value
            }
        })
    };
    let current = value_of(option, "currentValue");
    let mut seen = HashSet::new();
    let options: Vec<ProviderOptionChoice> = option
        .get("options")?
        .as_array()?
        .iter()
        .filter_map(|choice| {
            let id = value_of(choice, "value")?;
            seen.insert(id.clone()).then(|| ProviderOptionChoice {
                label: text(choice, "name", MAX_TEXT).unwrap_or_else(|| id.clone()),
                description: text(choice, "description", MAX_DESCRIPTION),
                is_default: (current.as_ref() == Some(&id)).then_some(true),
                id,
            })
        })
        .take(MAX_CHOICES)
        .collect();
    if options.is_empty() {
        return None;
    }
    Some(ProviderOptionDescriptor::Select {
        id: descriptor_id.to_owned(),
        label: label.to_owned(),
        description: text(option, "description", MAX_DESCRIPTION),
        current_value: current.filter(|current| options.iter().any(|o| &o.id == current)),
        options,
        prompt_injected_values: None,
        role: reasoning.then_some(ProviderOptionRole::Reasoning),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn option(id: &str, category: &str, current: Value, values: &[&str]) -> Value {
        let options: Vec<Value> = values.iter().map(|v| json!({"value": v})).collect();
        json!({"id": id, "category": category, "type": "select", "currentValue": current,
            "options": options})
    }

    fn ids(options: Value) -> Vec<String> {
        descriptors(&json!({"configOptions": options}))
            .into_iter()
            .map(|descriptor| match descriptor {
                ProviderOptionDescriptor::Select { id, options, .. } => {
                    let values: Vec<_> = options.into_iter().map(|o| o.id).collect();
                    format!("{id}={}", values.join(","))
                }
                ProviderOptionDescriptor::Boolean {
                    id, current_value, ..
                } => format!("{id}:{current_value:?}"),
            })
            .collect()
    }

    #[test]
    fn options_are_named_by_what_they_control() {
        assert_eq!(
            ids(json!([
                option("effort", "x", json!("low"), &["low", "extra_high"]),
                option("thought_level", "x", json!("low"), &["low"]),
                {"id": "fast", "type": "boolean", "currentValue": true},
                option("contextWindow", "x", json!("1m"), &["200k", "1m"]),
            ])),
            [
                "reasoning=low,xhigh",
                "fastMode:Some(true)",
                "contextWindow=200k,1m"
            ],
            "the first option of a kind is kept"
        );
        // "thinking" is a switch or a level by its values, and a category names an unknown id.
        assert_eq!(
            ids(json!([option(
                "thinking",
                "x",
                json!("on"),
                &["off", "on"]
            )])),
            ["reasoning=off,on"]
        );
        assert_eq!(
            ids(json!([
                option("deep", "thought_level", json!("maybe"), &["true", "false"]),
                option("budget", "thought_level", json!("8k"), &["8k", "16k"]),
            ])),
            ["thinking:None", "reasoning=8k,16k"]
        );
        // Both spellings of one level are one choice.
        assert_eq!(
            ids(json!([option(
                "reasoning",
                "x",
                json!("xhigh"),
                &["extra-high", "xhigh", "bad value", ""]
            )])),
            ["reasoning=xhigh"]
        );
    }

    #[test]
    fn malformed_catalogs_are_read_as_far_as_they_go() {
        for result in [
            json!({}),
            json!({"models": null}),
            json!({"models": {}}),
            json!([]),
        ] {
            assert!(parse(&result).is_empty(), "{result}");
        }
        let models = parse(&json!({"models": [
            {"name": "no value"}, {"value": " "}, {"value": "two words"}, 7,
            {"value": "a"}, {"value": "a", "name": "again"},
            {"value": "b", "name": "B", "configOptions": [
                {"id": "effort", "options": []}, {"options": [{"value": "x"}]}, null,
                {"id": "fast", "options": [{"value": "slow"}, {"value": "quick"}]},
            ]},
        ]}));
        let rows: Vec<_> = models
            .iter()
            .map(|m| (m.slug.as_str(), m.name.as_str()))
            .collect();
        assert_eq!(rows, [("a", "a"), ("b", "B")]);
        assert_eq!(
            models[1].capabilities.as_ref().unwrap().option_descriptors,
            Some(vec![])
        );
        let many: Vec<Value> = (0..MAX_MODELS + 5)
            .map(|n| json!({"value": format!("m{n}")}))
            .collect();
        assert_eq!(parse(&json!({"models": many})).len(), MAX_MODELS);
    }

    /// A server that never answers costs the timeout and no more, and leaves no models.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_silent_server_is_given_up_on() {
        let launch = Launch::new("/bin/sh")
            .arg("-c")
            .arg("while read -r _; do :; done; exec sleep 600");
        let started = std::time::Instant::now();
        assert!(
            discover(&launch, Duration::from_millis(200))
                .await
                .is_empty()
        );
        assert!(started.elapsed() < Duration::from_secs(30));
    }
}
