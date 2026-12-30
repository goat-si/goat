//! How the model and the mode of a thread are written to the agent's session.

use goat2_contracts::ModelSelection;
use serde_json::{Map, Value};

use crate::wire::{ModeState, SessionSetup, find_model_config_option, select_values};

/// One `session/set_config_option` write with v1 runtime `setConfigOption` semantics
/// (AcpSessionRuntime.ts:1023-1075, 1363-1420).
#[derive(Debug, Clone, PartialEq)]
pub struct ConfigWrite {
    pub config_id: String,
    /// A string, or a boolean for boolean options.
    pub value: Value,
    /// v1 `allowUnlistedValue`: send a value the select option does not list.
    pub allow_unlisted: bool,
    /// v1 `resendCurrentValue`: send even when the option already holds the value.
    pub resend_current: bool,
    /// v1 `configureSession` option loop (adapter.ts:6076-6113): skip when the live session lacks
    /// the option or does not list the value, and let a -32602 refusal pass.
    pub optional: bool,
}

impl ConfigWrite {
    /// A required write of a listed value, skipped when it is already current.
    pub fn new(config_id: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            config_id: config_id.into(),
            value: Value::String(value.into()),
            allow_unlisted: false,
            resend_current: false,
            optional: false,
        }
    }

    pub fn allow_unlisted(mut self) -> Self {
        self.allow_unlisted = true;
        self
    }

    pub fn resend_current(mut self) -> Self {
        self.resend_current = true;
        self
    }

    pub fn optional(mut self) -> Self {
        self.optional = true;
        self
    }
}

/// How the model of a selection is written to the session.
#[derive(Debug, Clone, PartialEq)]
pub enum ModelWrite {
    Keep,
    /// `session/set_config_option` on the model option.
    ConfigOption {
        config_id: String,
        value: String,
    },
    /// `session/set_model` (ACP session models), with optional `_meta`.
    SetModel {
        model_id: String,
        meta: Option<Map<String, Value>>,
    },
    /// The agent does not offer the model.
    Unavailable {
        message: String,
    },
    /// Config writes in order, each checked against the options the previous one returned (a
    /// model write and then the options that depend on the model, v1 `applyModelSelection` plus
    /// the `configureSession` option loop).
    ConfigOptions(Vec<ConfigWrite>),
    /// Several writes in order (v1 Grok `applyGrokSessionModelSelection`: the model, then the
    /// effort option of the new model).
    Sequence(Vec<ModelWrite>),
    /// Try the first write; when the agent rejects it, apply the second instead (v1 Grok protocol 1:
    /// an effort Grok refuses is skipped and the model is set without it).
    OrElse(Box<ModelWrite>, Box<ModelWrite>),
    /// `session/set_config_option` on the select option of `category`, read when the write runs
    /// (after earlier writes). Skipped when the session has no such option, when the option does not
    /// offer `value` or already holds it, and when the agent rejects it (v1 Grok `thought_level`).
    OptionalConfigByCategory {
        category: String,
        value: String,
    },
}

/// How the session mode for a runtime mode is written.
#[derive(Debug, Clone, PartialEq)]
pub enum ModeWrite {
    Keep,
    /// `session/set_mode`.
    SetMode(String),
    /// `session/set_config_option` on the mode option; the reported mode becomes the value.
    Config(ConfigWrite),
    /// The agent cannot run in the mode; session setup or the turn fails with this message.
    Unavailable(String),
}

/// What the session reports when a mode is written.
#[derive(Debug, Clone, Copy)]
pub struct ModeContext<'a> {
    pub modes: Option<&'a ModeState>,
    pub config_options: &'a [Value],
    /// The first mode write since the session was opened, loaded or resumed.
    pub first_write: bool,
    /// The mode the session reported before GOAT's full-access write, while the session is still
    /// in the mode that write set; None otherwise (no such write, or the agent changed mode since).
    pub before_full_access: Option<&'a str>,
}

/// v1 `AcpSessionRuntime.setMode` (AcpSessionRuntime.ts:2068-2098): nothing when the mode is
/// current; `session/set_mode` for agents that report modes without a `category: "mode"` select
/// option; otherwise a write of that option (or `mode`), refused when the option does not list it.
pub fn runtime_set_mode(mode_id: &str, context: &ModeContext<'_>) -> ModeWrite {
    if context
        .modes
        .is_some_and(|modes| modes.current_mode_id == mode_id)
    {
        return ModeWrite::Keep;
    }
    let option = context.config_options.iter().find(|option| {
        option.get("category").and_then(Value::as_str) == Some("mode")
            && option.get("type").and_then(Value::as_str) == Some("select")
    });
    match option {
        None if context.modes.is_some() => ModeWrite::SetMode(mode_id.to_owned()),
        _ => ModeWrite::Config(ConfigWrite::new(
            option
                .and_then(crate::wire::config_option_id)
                .unwrap_or("mode"),
            mode_id,
        )),
    }
}

/// v1 runtime `setModel`: write the model option when the agent lists the model, else
/// `session/set_model` when the agent reports session models; keep when it is already current.
pub fn default_model_write(selection: &ModelSelection, setup: &SessionSetup) -> ModelWrite {
    model_write_with_custom(selection, setup, &[])
}

/// [default_model_write] for agents with configured custom models: v1 writes a custom model id
/// without checking the agent's list and lets the agent validate it (`adapter.ts:5936-6016`,
/// `AcpSessionRuntime.ts:1063-1068`). `auto` is left as the agent has it, like `default`.
pub fn model_write_with_custom(
    selection: &ModelSelection,
    setup: &SessionSetup,
    custom_models: &[String],
) -> ModelWrite {
    let model = selection.model.trim();
    if model.is_empty() || model == "default" {
        return ModelWrite::Keep;
    }
    let custom = custom_models.iter().any(|m| m == model);
    if let Some(option) = find_model_config_option(&setup.config_options) {
        let current = option.get("currentValue").and_then(Value::as_str);
        if current == Some(model) {
            return ModelWrite::Keep;
        }
        let config_id = crate::wire::config_option_id(option)
            .unwrap_or("model")
            .to_owned();
        if custom
            || select_values(option)
                .iter()
                .any(|(value, _)| value == model)
        {
            return ModelWrite::ConfigOption {
                config_id,
                value: model.to_owned(),
            };
        }
        if model == "auto" {
            return ModelWrite::Keep;
        }
        return ModelWrite::Unavailable {
            message: format!("Model '{model}' is not offered by this agent."),
        };
    }
    if let Some(models) = &setup.models {
        if models.current_model_id == model {
            return ModelWrite::Keep;
        }
        if !custom && model == "auto" && !models.available.iter().any(|(id, _, _)| id == model) {
            return ModelWrite::Keep;
        }
        return ModelWrite::SetModel {
            model_id: model.to_owned(),
            meta: None,
        };
    }
    ModelWrite::Keep
}
