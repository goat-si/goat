//! The model of a selection as cursor-agent's parameterized picker takes it.
//!
//! With `clientCapabilities._meta.parameterizedModelPicker` the ACP session lists base models in the
//! `model` option and the current model's own parameters beside it: `effort` or `reasoning`,
//! `thinking`, `fast`, `context`, all select options with string values (`"true"` / `"false"` for
//! switches). Checked against cursor-agent 2026.12.23: each model lists its own parameters, only after it
//! became the current one, and an unlisted id or value is refused with -32602. The CLI's own names
//! (`--list-models`, which GOAT's picker shows) join a base model and its parameters in one slug.
//!
//! Options picked beside a model follow the model write and are skipped when the model does not
//! list them, as for every ACP agent. The parts of a slug are required: a variant the model does not
//! offer refuses the turn, since running another variant under that name would mislead.
use goat2_contracts::{ModelSelection, ProviderOptionSelection, ProviderOptionSelectionValue};
use goat2_engine_acp::flavor::{ConfigWrite, ModelWrite, model_write_with_custom};
use goat2_engine_acp::wire::{
    SessionSetup, config_option_id, find_model_config_option, select_values,
};
use serde_json::Value;

/// The ids cursor-agent gives a model's effort parameter.
const EFFORT_IDS: [&str; 2] = ["effort", "reasoning"];
/// Every effort name Cursor's slugs end in.
const EFFORTS: [&str; 8] = [
    "none",
    "minimal",
    "low",
    "medium",
    "high",
    "xhigh",
    "extra-high",
    "max",
];

/// A slug taken apart: a listed base model and the parameters its suffix names.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Composite {
    base: String,
    effort: Option<String>,
    thinking: bool,
    fast: bool,
}

/// The parameters `suffix` names (`high-thinking-fast`), each at most once, or None when any part of
/// it is something else.
fn parameters(suffix: &str) -> Option<(Option<String>, bool, bool)> {
    let (mut effort, mut thinking, mut fast) = (None, false, false);
    let mut rest = Some(suffix);
    while let Some(text) = rest {
        let word = EFFORTS
            .iter()
            .chain(&["thinking", "fast"])
            .find(|word| {
                text.strip_prefix(**word)
                    .is_some_and(|after| after.is_empty() || after.starts_with('-'))
            })
            .copied()?;
        match word {
            "thinking" if !thinking => thinking = true,
            "fast" if !fast => fast = true,
            "thinking" | "fast" => return None,
            _ if effort.is_none() => effort = Some(word.to_owned()),
            _ => return None,
        }
        rest = text[word.len()..].strip_prefix('-');
    }
    Some((effort, thinking, fast))
}

/// The longest listed model that `slug` extends with nothing but parameters.
fn decompose(slug: &str, listed: &[String]) -> Option<Composite> {
    let mut bases: Vec<&String> = listed.iter().collect();
    bases.sort_by_key(|base| std::cmp::Reverse(base.len()));
    bases.into_iter().find_map(|base| {
        let suffix = slug.strip_prefix(base.as_str())?.strip_prefix('-')?;
        let (effort, thinking, fast) = parameters(suffix)?;
        Some(Composite {
            base: base.clone(),
            effort,
            thinking,
            fast,
        })
    })
}

/// An effort in every spelling Cursor lists it under, the asked one last so that it wins where a
/// model lists both.
fn effort_spellings(value: &str) -> Vec<&str> {
    match value {
        "xhigh" => vec!["extra-high", "xhigh"],
        "extra-high" => vec!["xhigh", "extra-high"],
        other => vec![other],
    }
}

fn wire_value(value: &ProviderOptionSelectionValue) -> String {
    match value {
        ProviderOptionSelectionValue::Text(text) => text.trim().to_owned(),
        ProviderOptionSelectionValue::Flag(flag) => flag.to_string(),
    }
}

/// One picked option as optional writes of Cursor's own option.
fn option_writes(option: &ProviderOptionSelection) -> Vec<ModelWrite> {
    let value = wire_value(&option.value);
    if value.is_empty() {
        return Vec::new();
    }
    let optional = |id: &str, value: &str| ConfigWrite::new(id, value).optional();
    let id = match option.id.as_str() {
        "effort" | "reasoning" | "reasoningEffort" | "reasoning_effort" | "thought_level" => {
            let spellings = effort_spellings(&value);
            let mut writes = vec![ModelWrite::ConfigOptions(
                EFFORT_IDS
                    .iter()
                    .flat_map(|id| spellings.iter().map(|value| optional(id, value)))
                    .collect(),
            )];
            // An effort option under another id: skipped when the ones above took the value.
            writes.extend(
                spellings
                    .iter()
                    .map(|value| ModelWrite::OptionalConfigByCategory {
                        category: "thought_level".into(),
                        value: (*value).to_owned(),
                    }),
            );
            return writes;
        }
        "fastMode" | "fast" => "fast",
        "contextWindow" | "context" => "context",
        // The model and the mode are GOAT's to write.
        "model" | "mode" => return Vec::new(),
        other => other,
    };
    vec![ModelWrite::ConfigOptions(vec![optional(id, &value)])]
}

/// The parameters of a slug as required writes. Effort goes to whichever id and spelling the model
/// lists; with none the turn is refused.
fn composite_writes(slug: &str, composite: &Composite) -> Vec<ModelWrite> {
    let refused = |what: &str| ModelWrite::Unavailable {
        message: format!(
            "Model '{slug}' is not offered by Cursor: '{}' has no {what}.",
            composite.base
        ),
    };
    let required = |id: &str, value: &str, or: ModelWrite| {
        ModelWrite::OrElse(
            Box::new(ModelWrite::ConfigOptions(vec![ConfigWrite::new(id, value)])),
            Box::new(or),
        )
    };
    let mut writes = Vec::new();
    if let Some(effort) = &composite.effort {
        let mut write = refused(&format!("effort '{effort}'"));
        for id in EFFORT_IDS.iter().rev() {
            for value in effort_spellings(effort) {
                write = required(id, value, write);
            }
        }
        writes.push(write);
    }
    for (wanted, id, what) in [
        (composite.thinking, "thinking", "thinking switch"),
        (composite.fast, "fast", "fast mode"),
    ] {
        if wanted {
            writes.push(required(id, "true", refused(what)));
        }
    }
    writes
}

/// The write for `selection`: the model (Cursor's `default` for `auto` where it lists no `auto`), then
/// its parameters. `custom_models` are ids the person configured: they are sent as they are and the
/// agent decides.
pub fn cursor_model_write(
    selection: &ModelSelection,
    setup: &SessionSetup,
    custom_models: &[String],
) -> ModelWrite {
    let asked = selection.model.trim();
    let option = find_model_config_option(&setup.config_options);
    let listed: Vec<String> = match (option, &setup.models) {
        (Some(option), _) => select_values(option)
            .into_iter()
            .map(|(id, _)| id)
            .collect(),
        (None, Some(models)) => models
            .available
            .iter()
            .map(|(id, _, _)| id.clone())
            .collect(),
        (None, None) => Vec::new(),
    };
    let is_listed = |model: &str| listed.iter().any(|id| id == model);
    let direct = |model: &str| {
        model_write_with_custom(
            &ModelSelection {
                model: model.to_owned(),
                ..selection.clone()
            },
            setup,
            custom_models,
        )
    };
    let composite = (!is_listed(asked) && !custom_models.iter().any(|id| id == asked))
        .then(|| decompose(asked, &listed))
        .flatten()
        .filter(|_| option.is_some());
    let mut writes = Vec::new();
    match (&composite, option) {
        (Some(composite), _) => {
            writes.push(direct(&composite.base));
            writes.extend(composite_writes(asked, composite));
        }
        // `default` means "leave the agent's model" in GOAT, so Cursor's model of that name is
        // written here and not through the shared rule.
        (None, Some(option)) if asked == "auto" && !is_listed("auto") && is_listed("default") => {
            if option.get("currentValue").and_then(Value::as_str) != Some("default") {
                writes.push(ModelWrite::ConfigOption {
                    config_id: config_option_id(option).unwrap_or("model").to_owned(),
                    value: "default".into(),
                });
            }
        }
        (None, None) if asked == "auto" && !is_listed("auto") && is_listed("default") => {
            if setup.models.as_ref().map(|m| m.current_model_id.as_str()) != Some("default") {
                writes.push(ModelWrite::SetModel {
                    model_id: "default".into(),
                    meta: None,
                });
            }
        }
        _ => writes.push(direct(asked)),
    }
    for option in selection.options.iter().flatten() {
        writes.extend(option_writes(option));
    }
    writes.retain(|write| *write != ModelWrite::Keep);
    match writes.len() {
        0 => ModelWrite::Keep,
        1 => writes.remove(0),
        _ => ModelWrite::Sequence(writes),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn selection(model: &str) -> ModelSelection {
        ModelSelection {
            instance_id: "cursor".into(),
            model: model.into(),
            options: None,
        }
    }

    fn setup(current: &str, models: &[&str]) -> SessionSetup {
        SessionSetup {
            config_options: vec![json!({"id":"model","category":"model","type":"select",
                "currentValue":current,
                "options":models.iter().map(|m| json!({"value":m,"name":m})).collect::<Vec<_>>()})],
            ..Default::default()
        }
    }

    fn model_option(value: &str) -> ModelWrite {
        ModelWrite::ConfigOption {
            config_id: "model".into(),
            value: value.into(),
        }
    }

    fn parts(slug: &str, listed: &[&str]) -> Option<(String, Option<String>, bool, bool)> {
        let listed: Vec<String> = listed.iter().map(|s| (*s).to_owned()).collect();
        decompose(slug, &listed).map(|c| (c.base, c.effort, c.thinking, c.fast))
    }

    #[test]
    fn a_slug_is_taken_apart_against_the_longest_listed_model() {
        let listed = ["gpt-5.1", "gpt-5.1-codex", "gpt-5.1-codex-max", "opus"];
        let some = |base: &str, effort: Option<&str>, thinking, fast| {
            Some((base.to_owned(), effort.map(str::to_owned), thinking, fast))
        };
        assert_eq!(
            parts("gpt-5.1-codex-max-high", &listed),
            some("gpt-5.1-codex-max", Some("high"), false, false)
        );
        assert_eq!(
            parts("gpt-5.1-extra-high-fast", &listed),
            some("gpt-5.1", Some("extra-high"), false, true)
        );
        for slug in ["opus-high-thinking-fast", "opus-thinking-high-fast"] {
            assert_eq!(parts(slug, &listed), some("opus", Some("high"), true, true));
        }
        for other in [
            "gpt-5.1-mini",
            "gpt-5.1-high-low",
            "gpt-5.1-fast-fast",
            "gpt-5.1-",
            "gpt-5.1-highest",
            "gpt-5.10",
            "o",
        ] {
            assert_eq!(parts(other, &listed), None, "{other}");
        }
    }

    #[test]
    fn a_listed_or_custom_model_is_written_as_it_is() {
        let models = setup("default", &["default", "gpt-5.1", "gpt-5.1-high"]);
        let write =
            |model: &str, custom: &[String]| cursor_model_write(&selection(model), &models, custom);
        assert_eq!(write("gpt-5.1-high", &[]), model_option("gpt-5.1-high"));
        let custom = ["team-model".to_owned(), "gpt-5.1-low".to_owned()];
        assert_eq!(write("team-model", &custom), model_option("team-model"));
        assert_eq!(write("gpt-5.1-low", &custom), model_option("gpt-5.1-low"));
        assert!(matches!(
            write("team-model", &[]),
            ModelWrite::Unavailable { .. }
        ));
    }

    #[test]
    fn auto_uses_the_model_that_stands_for_it() {
        let write = |current: &str, models: &[&str]| {
            cursor_model_write(&selection("auto"), &setup(current, models), &[])
        };
        assert_eq!(write("gpt", &["default", "gpt"]), model_option("default"));
        assert_eq!(write("default", &["default", "gpt"]), ModelWrite::Keep);
        assert_eq!(
            write("gpt", &["auto", "default", "gpt"]),
            model_option("auto")
        );
        assert_eq!(write("gpt", &["gpt"]), ModelWrite::Keep);
        // The same where the session lists its models without a config option.
        let models = |current: &str, listed: &[&str]| {
            let setup = SessionSetup {
                models: Some(goat2_engine_acp::wire::ModelState {
                    current_model_id: current.into(),
                    available: listed
                        .iter()
                        .map(|id| ((*id).to_owned(), (*id).to_owned(), None))
                        .collect(),
                }),
                ..Default::default()
            };
            cursor_model_write(&selection("auto"), &setup, &[])
        };
        assert_eq!(
            models("gpt", &["default", "gpt"]),
            ModelWrite::SetModel {
                model_id: "default".into(),
                meta: None
            }
        );
        assert_eq!(models("default", &["default", "gpt"]), ModelWrite::Keep);
        assert_eq!(models("gpt", &["gpt"]), ModelWrite::Keep);
    }

    #[test]
    fn options_follow_the_model_and_never_name_the_model_or_mode() {
        let mut picked = selection("gpt");
        let text = |id: &str, value: &str| ProviderOptionSelection {
            id: id.into(),
            value: ProviderOptionSelectionValue::Text(value.into()),
        };
        picked.options = Some(vec![
            text("contextWindow", "1m"),
            text("mode", "plan"),
            text("model", "other"),
            text("fastMode", " "),
        ]);
        assert_eq!(
            cursor_model_write(&picked, &setup("default", &["default", "gpt"]), &[]),
            ModelWrite::Sequence(vec![
                model_option("gpt"),
                ModelWrite::ConfigOptions(vec![ConfigWrite::new("context", "1m").optional()]),
            ])
        );
    }
}
