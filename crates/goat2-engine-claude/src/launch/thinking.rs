//! The `--thinking` and `--thinking-display` launch arguments and models that always think.
//!
//! GOAT writes each flag at most once: the person's launch arguments are folded with GOAT's own
//! default (adaptive thinking with summaries, v1 `makeClaudeQueryOptions`). Claude 5.6 and every
//! other model without a thinking switch cannot run with thinking off, so nothing that turns it off
//! reaches their command line or settings.

use super::*;

const ALWAYS_THINKING: &str = "alwaysThinkingEnabled";
const OMITTED: &str = "omitted";
/// The `--thinking-display` values GOAT passes on. Claude Code 2.1.355 names the one-title-per-
/// stretch display `highlights` and refuses `titles` at startup.
const DISPLAYS: [&str; 4] = ["summarized", "titles", "highlights", OMITTED];

fn is_disabled(mode: &str) -> bool {
    mode.eq_ignore_ascii_case("disabled")
}

/// Values of `--thinking` a model that always thinks refuses.
fn refused_when_mandatory(mode: &str) -> bool {
    is_disabled(mode) || mode.eq_ignore_ascii_case("between_tools")
}

/// The thinking flags of the launch arguments; the last valid one of each wins, as in the CLI.
#[derive(Debug, Default)]
pub(super) struct ThinkingArgs {
    mode: Option<String>,
    display: Option<String>,
}

impl ThinkingArgs {
    /// `--thinking <mode>`.
    pub(super) fn set_mode(&mut self, value: Option<String>) {
        let value = value.map(|v| v.trim().to_owned());
        self.mode = value.filter(|v| !v.is_empty()).or(self.mode.take());
    }

    /// `--thinking-display <display>`; an unknown value leaves GOAT's default in place.
    pub(super) fn set_display(&mut self, value: Option<String>) {
        let value = value.map(|v| v.trim().to_owned());
        match value.filter(|v| DISPLAYS.contains(&v.as_str())) {
            Some(value) => self.display = Some(value),
            None => tracing::warn!("ignored an unknown --thinking-display launch argument"),
        }
    }

    /// Adds the flags for `model` to `args` and `showThinkingSummaries` to `settings`.
    pub(super) fn apply(
        self,
        model: &CompiledModel,
        args: &mut Vec<String>,
        settings: &mut Map<String, Value>,
    ) {
        let mode = self
            .mode
            .filter(|mode| !(model.mandatory_thinking && refused_when_mandatory(mode)));
        let thinks = model.thinking_enabled() && !mode.as_deref().is_some_and(is_disabled);
        let display = self
            .display
            .or_else(|| thinks.then(|| "summarized".to_owned()));
        let shows = thinks && display.as_deref() != Some(OMITTED);
        if let Some(mode) = mode.or_else(|| shows.then(|| "adaptive".to_owned())) {
            args.extend(["--thinking".to_owned(), mode]);
        }
        if let Some(display) = display {
            args.extend(["--thinking-display".to_owned(), display]);
        }
        if shows {
            settings.insert("showThinkingSummaries".into(), json!(true));
        }
    }
}

impl CompiledModel {
    /// Marks the model as one that cannot run with thinking off and drops a choice to turn it off.
    pub(crate) fn require_thinking(&mut self) {
        self.mandatory_thinking = true;
        self.settings
            .retain(|(key, value)| *value || key != ALWAYS_THINKING);
    }

    pub(super) fn thinking_enabled(&self) -> bool {
        self.mandatory_thinking
            || !self
                .settings
                .iter()
                .any(|(key, value)| key == ALWAYS_THINKING && !value)
    }

    /// Adds the model's own settings to a launch's `--settings` object. For a model that always
    /// thinks, `alwaysThinkingEnabled: false` is removed whoever set it.
    pub(super) fn apply_settings(&self, settings: &mut Map<String, Value>) {
        for (key, value) in &self.settings {
            settings.insert(key.clone(), json!(value));
        }
        if self.mandatory_thinking && settings.get(ALWAYS_THINKING) == Some(&Value::Bool(false)) {
            settings.remove(ALWAYS_THINKING);
        }
    }
}

/// Whether the launch arguments (`launch_settings` is their `--settings` object) turn thinking off
/// or down for a model that allows it. A live process keeps those flags across `set_model`, so a
/// switch between a model that always thinks and one that does not needs a new process then.
pub(crate) fn launch_limits_thinking(
    launch_args: &[String],
    launch_settings: &Map<String, Value>,
) -> bool {
    let mut thinking = ThinkingArgs::default();
    for (name, value, _) in build::parse_launch_args(launch_args) {
        if name == "thinking" {
            thinking.set_mode(value);
        }
    }
    thinking.mode.as_deref().is_some_and(refused_when_mandatory)
        || launch_settings.get(ALWAYS_THINKING) == Some(&Value::Bool(false))
}

#[cfg(test)]
#[path = "thinking_tests.rs"]
mod tests;
