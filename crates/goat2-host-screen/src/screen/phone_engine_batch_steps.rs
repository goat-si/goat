//! The steps of a `phone.batch`, read and checked whole before the first one runs.

use goat2_contracts::remote_phone::{
    REMOTE_PHONE_BATCH_MAX_STEPS, REMOTE_PHONE_BATCH_SLEEP_MAX_MS, RemotePhoneBatchStep,
    RemotePhoneMethod, SKIP_UNCHANGED_KEYS, is_valid_final_observe,
};
use goat2_phone::ScreenAssertion;
use serde_json::{Map, Value, json};

use super::*;

/// Closed set of step methods permitted inside `phone_batch`.
/// Structurally excludes `fill_secret`, `fill_login`, `wait_auth`, `bind`, `describe`,
/// `claim_control`, `release_control`, `release_hid`, `emergency_stop`, and nested `batch`.
#[derive(Debug, Clone)]
pub(super) enum PhoneBatchStep {
    Tap {
        args: Value,
        uses_ref: bool,
    },
    Type {
        args: Value,
    },
    Swipe {
        args: Value,
    },
    Press {
        args: Value,
    },
    PressKey {
        args: Value,
    },
    OpenApp {
        args: Value,
        bundle_id: String,
        resolved_from: Option<Value>,
    },
    WaitFor {
        args: Value,
    },
    WaitGone {
        args: Value,
    },
    WaitStable {
        args: Value,
    },
    Observe {
        args: Value,
    },
    Assert {
        args: Value,
        assertion: ScreenAssertion,
    },
    Sleep {
        args: Value,
        ms: u64,
    },
}

impl PhoneBatchStep {
    pub(super) fn method_name(&self) -> &'static str {
        match self {
            Self::Tap { .. } => "tap",
            Self::Type { .. } => "type",
            Self::Swipe { .. } => "swipe",
            Self::Press { .. } => "press",
            Self::PressKey { .. } => "press_key",
            Self::OpenApp { .. } => "open_app",
            Self::WaitFor { .. } => "wait_for",
            Self::WaitGone { .. } => "wait_gone",
            Self::WaitStable { .. } => "wait_stable",
            Self::Observe { .. } => "observe",
            Self::Assert { .. } => "assert",
            Self::Sleep { .. } => "sleep",
        }
    }

    pub(super) fn args_value(&self) -> &Value {
        match self {
            Self::Tap { args, .. }
            | Self::Type { args }
            | Self::Swipe { args }
            | Self::Press { args }
            | Self::PressKey { args }
            | Self::OpenApp { args, .. }
            | Self::WaitFor { args }
            | Self::WaitGone { args }
            | Self::WaitStable { args }
            | Self::Observe { args }
            | Self::Assert { args, .. }
            | Self::Sleep { args, .. } => args,
        }
    }

    pub(super) fn is_mutating(&self) -> bool {
        matches!(
            self,
            Self::Tap { .. }
                | Self::Type { .. }
                | Self::Swipe { .. }
                | Self::Press { .. }
                | Self::PressKey { .. }
                | Self::OpenApp { .. }
        )
    }

    pub(super) fn uses_element_ref(&self) -> bool {
        match self {
            Self::Tap { uses_ref, .. } => *uses_ref,
            Self::Type { .. } => true,
            _ => false,
        }
    }

    pub(super) fn step_snapshot_id(&self) -> Option<&str> {
        let args = match self {
            Self::Tap { args, .. } | Self::Type { args } => args,
            _ => return None,
        };
        args.get("snapshotId")
            .or_else(|| args.get("snapshot_id"))
            .and_then(Value::as_str)
    }
}

pub(super) struct ParsedBatch {
    pub(super) steps: Vec<PhoneBatchStep>,
    pub(super) expected_fg: Option<String>,
    pub(super) final_observe: Option<Value>,
}

fn parse_final_observe(args: &Value) -> Result<Option<Value>, PhoneError> {
    let Some(raw) = args.get("finalObserve") else {
        return Ok(None);
    };
    if !is_valid_final_observe(raw) {
        return Err(invalid_arg(
            "phone.batch finalObserve must be true or an object of phone.observe options.",
        ));
    }
    let mut options = match raw {
        Value::Bool(false) => return Ok(None),
        Value::Bool(true) => json!({}),
        options => options.clone(),
    };
    // As for the steps: the batch hands back its last picture, so always take that one.
    if let Some(map) = options.as_object_mut() {
        for key in SKIP_UNCHANGED_KEYS {
            map.remove(key);
        }
    }
    super::handlers::observe_options(&options)?;
    Ok(Some(options))
}

pub(super) fn parse_batch_steps(args: &Value) -> Result<ParsedBatch, PhoneError> {
    let Some(obj) = args.as_object() else {
        return Err(invalid_arg(
            "phone.batch requires an object argument with steps.",
        ));
    };
    if let Some(stop_flag) = obj.get("stopOnFailure")
        && stop_flag != &Value::Bool(true)
    {
        return Err(invalid_arg(
            "phone.batch always stops on the first failure; stopOnFailure: false is forbidden.",
        ));
    }
    for key in obj.keys() {
        if !matches!(
            key.as_str(),
            "steps" | "expectedForegroundBundle" | "stopOnFailure" | "finalObserve"
        ) {
            return Err(invalid_arg("Unknown option passed to phone.batch."));
        }
    }
    let expected_fg = match obj.get("expectedForegroundBundle") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() || trimmed.len() > 256 {
                return Err(invalid_arg(
                    "expectedForegroundBundle must be a nonempty string up to 256 characters.",
                ));
            }
            Some(trimmed.to_owned())
        }
        Some(_) => {
            return Err(invalid_arg("expectedForegroundBundle must be a string."));
        }
    };
    let Some(raw_steps) = obj.get("steps").and_then(Value::as_array) else {
        return Err(invalid_arg("phone.batch requires a non-empty steps array."));
    };
    if raw_steps.is_empty() || raw_steps.len() > REMOTE_PHONE_BATCH_MAX_STEPS {
        return Err(invalid_arg(
            "phone.batch accepts between 1 and 16 steps per batch.",
        ));
    }

    let mut steps = Vec::with_capacity(raw_steps.len());
    for raw in raw_steps {
        let Some(step_obj) = raw.as_object() else {
            return Err(invalid_arg("Every phone.batch step must be an object."));
        };
        if step_obj.keys().any(|k| k != "method" && k != "args") {
            return Err(invalid_arg(
                "Each phone.batch step may only contain method and args fields.",
            ));
        }
        let Some(method_str) = step_obj.get("method").and_then(Value::as_str) else {
            return Err(invalid_arg(
                "Each phone.batch step requires a string method.",
            ));
        };
        let Some(step_kind) = RemotePhoneBatchStep::from_wire(method_str) else {
            return Err(invalid_arg(
                "phone.batch step method is not allowed (secrets, auth, control, and nested batches are forbidden).",
            ));
        };
        let mut step_args_map: Map<String, Value> = match step_obj.get("args") {
            None | Some(Value::Null) => Map::new(),
            Some(Value::Object(map)) => map.clone(),
            Some(_) => {
                return Err(invalid_arg("phone.batch step args must be an object."));
            }
        };
        let allowed_keys = step_kind.arg_keys();
        if step_args_map
            .keys()
            .any(|k| !allowed_keys.contains(&k.as_str()))
        {
            return Err(invalid_arg(
                "phone.batch step contains an unrecognized or forbidden argument key.",
            ));
        }
        // A batch hands back one picture, its last: always send that one.
        for key in SKIP_UNCHANGED_KEYS {
            step_args_map.remove(key);
        }
        let step_args = Value::Object(step_args_map);
        let RemotePhoneBatchStep::Method(remote_method) = step_kind else {
            let ms = step_args
                .get("ms")
                .and_then(Value::as_u64)
                .filter(|ms| (1..=REMOTE_PHONE_BATCH_SLEEP_MAX_MS).contains(ms))
                .ok_or_else(|| {
                    invalid_arg(
                        "phone.batch sleep step requires ms, a whole number from 1 to 5000.",
                    )
                })?;
            steps.push(PhoneBatchStep::Sleep {
                args: step_args,
                ms,
            });
            continue;
        };
        let parsed = match remote_method {
            RemotePhoneMethod::Tap => {
                let has_coords = step_args.get("x").and_then(Value::as_f64).is_some()
                    && step_args.get("y").and_then(Value::as_f64).is_some();
                if !has_coords {
                    let _ = parse_phone_ref_and_snapshot(&step_args)?;
                }
                PhoneBatchStep::Tap {
                    args: step_args,
                    uses_ref: !has_coords,
                }
            }
            RemotePhoneMethod::Type => {
                let _ = parse_phone_ref_and_snapshot(&step_args)?;
                if step_args.get("text").and_then(Value::as_str).is_none() {
                    return Err(invalid_arg("phone.batch type step requires a text string."));
                }
                PhoneBatchStep::Type { args: step_args }
            }
            RemotePhoneMethod::Swipe => {
                for key in ["startX", "startY", "endX", "endY"] {
                    if step_args
                        .get(key)
                        .and_then(Value::as_f64)
                        .is_none_or(|v| !v.is_finite())
                    {
                        return Err(invalid_arg(
                            "phone.batch swipe step requires finite startX, startY, endX, endY.",
                        ));
                    }
                }
                super::surface::swipe_style(&step_args)?;
                PhoneBatchStep::Swipe { args: step_args }
            }
            RemotePhoneMethod::Press => {
                let _ = parse_nonempty_str(&step_args, "button", "button")?;
                PhoneBatchStep::Press { args: step_args }
            }
            RemotePhoneMethod::PressKey => {
                let key = parse_nonempty_str(&step_args, "key", "key")?;
                if key.chars().count() > 64 {
                    return Err(invalid_arg(
                        "phone.batch press_key step key must be at most 64 characters.",
                    ));
                }
                PhoneBatchStep::PressKey { args: step_args }
            }
            RemotePhoneMethod::OpenApp => {
                let bundle_id = parse_nonempty_str(&step_args, "bundleId", "bundle_id")?;
                PhoneBatchStep::OpenApp {
                    args: step_args,
                    bundle_id,
                    resolved_from: None,
                }
            }
            RemotePhoneMethod::WaitFor => {
                super::waits::check_wait_args(&step_args, false)?;
                PhoneBatchStep::WaitFor { args: step_args }
            }
            RemotePhoneMethod::WaitGone => {
                super::waits::check_wait_args(&step_args, false)?;
                PhoneBatchStep::WaitGone { args: step_args }
            }
            RemotePhoneMethod::WaitStable => {
                super::waits::check_wait_args(&step_args, true)?;
                PhoneBatchStep::WaitStable { args: step_args }
            }
            RemotePhoneMethod::Observe => {
                super::handlers::observe_options(&step_args)?;
                PhoneBatchStep::Observe { args: step_args }
            }
            RemotePhoneMethod::Assert => PhoneBatchStep::Assert {
                assertion: super::assert::parse_assertion(&step_args)?,
                args: step_args,
            },
            _ => {
                return Err(invalid_arg("phone.batch step method is not allowed."));
            }
        };
        steps.push(parsed);
    }

    Ok(ParsedBatch {
        steps,
        expected_fg,
        final_observe: parse_final_observe(args)?,
    })
}
