//! What Aside says about its plan: the weekly allowance, add-on credits and the trial, from
//! `aside usage --json` and from the Remote Control subscription endpoint.

use serde::{Deserialize, Serialize};
use serde_json::{Number, Value};

use crate::errors::AsideError;

/// Plan and weekly quota information returned by official Aside usage API / CLI.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AsideUsageSummary {
    pub plan_slug: Option<String>,
    pub plan_name: Option<String>,
    pub remaining_percent: Option<u8>,
    pub resets_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_percent: Option<u8>,
    /// Credits bought on top of the plan, as Aside counts them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub add_on_credits: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_trial: Option<bool>,
}

impl AsideUsageSummary {
    /// Reads `aside usage --json`. A reply that names neither a plan nor a weekly allowance is an
    /// error, also when the command succeeded: it proves no working account.
    pub fn from_cli(reply: &Value) -> Result<Self, AsideError> {
        if reply.get("plan").is_none() && reply.get("weekly").is_none() {
            let stated = ["/error/message", "/error", "/message"]
                .into_iter()
                .find_map(|field| reply.pointer(field)?.as_str());
            return Err(match stated {
                Some(message) => AsideError::classify(message),
                None => AsideError::internal("aside usage returned no plan or weekly allowance"),
            });
        }
        let (plan, weekly) = (reply.get("plan"), reply.get("weekly"));
        Ok(Self::read(
            plan,
            weekly,
            &[Some(reply), weekly, plan],
            "resetsAt",
        ))
    }

    /// Reads `GET /billing/v2/subscription`.
    pub fn from_subscription(body: &Value) -> Self {
        let subscription = body.get("subscription");
        let plan = body.pointer("/subscription/plan");
        let credit = body.get("credit");
        Self::read(
            plan,
            credit,
            &[Some(body), credit, subscription, plan],
            "refresh_at",
        )
    }

    /// `anywhere`: the objects that can hold the add-on credits and the trial flag.
    fn read(
        plan: Option<&Value>,
        weekly: Option<&Value>,
        anywhere: &[Option<&Value>],
        reset_field: &str,
    ) -> Self {
        let used = field(&[weekly], &["usedPercent", "used_percent"]).and_then(percent);
        let remaining =
            field(&[weekly], &["remainingPercent", "remaining_percent"]).and_then(percent);
        let text = |of: Option<&Value>, name: &str| {
            field(&[of], &[name])
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        Self {
            plan_slug: text(plan, "slug"),
            plan_name: text(plan, "name"),
            // A sliver that is left counts as left, so neither value says "used up" too early.
            remaining_percent: remaining
                .map(|left| left.ceil())
                .or(used.map(|used| (100.0 - used).ceil()))
                .map(|percent| percent as u8),
            used_percent: used
                .map(|used| used.floor())
                .or(remaining.map(|left| (100.0 - left).floor()))
                .map(|percent| percent as u8),
            resets_at: text(weekly, reset_field),
            add_on_credits: field(anywhere, &["addOnCredits", "add_on_credits"]).and_then(credits),
            is_trial: field(anywhere, &["is_trial", "isTrial"]).and_then(Value::as_bool),
        }
    }

    /// "Pro" or "Pro Trial".
    pub fn plan_label(&self) -> Option<String> {
        let name = self.plan_name.as_deref()?.trim();
        if name.is_empty() {
            return None;
        }
        let named_trial = name.to_ascii_lowercase().contains("trial");
        Some(if self.is_trial == Some(true) && !named_trial {
            format!("{name} Trial")
        } else {
            name.to_owned()
        })
    }

    /// "63%", with the add-on credits when there are any.
    pub fn status_label(&self) -> Option<String> {
        let percent = self.remaining_percent.map(|percent| format!("{percent}%"));
        let credits = self
            .add_on_credits
            .as_ref()
            .filter(|credits| credits.as_f64().is_some_and(|amount| amount > 0.0))
            .map(|credits| format!("{credits} add-on credits"));
        match (percent, credits) {
            (Some(percent), Some(credits)) => Some(format!("{percent} · {credits}")),
            (percent, credits) => percent.or(credits),
        }
    }
}

/// The first of `names` that is set in the first of `objects` that has one.
fn field<'a>(objects: &[Option<&'a Value>], names: &[&str]) -> Option<&'a Value> {
    objects.iter().flatten().find_map(|object| {
        names
            .iter()
            .find_map(|name| object.get(*name).filter(|value| !value.is_null()))
    })
}

fn percent(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .filter(|percent| percent.is_finite())
        .map(|percent| percent.clamp(0.0, 100.0))
}

/// An amount as a number or as decimal text; any other shape is left out.
fn credits(value: &Value) -> Option<Number> {
    let number = match value {
        Value::Number(number) => number.clone(),
        Value::String(text) => serde_json::from_str(text.trim()).ok()?,
        _ => return None,
    };
    number
        .as_f64()
        .is_some_and(|amount| amount >= 0.0)
        .then_some(number)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_nearly_spent_allowance_is_not_shown_as_spent() {
        let usage = AsideUsageSummary::from_cli(&json!({"weekly": {"usedPercent": 99.6}})).unwrap();
        assert_eq!(
            (usage.used_percent, usage.remaining_percent),
            (Some(99), Some(1))
        );
        let spent = AsideUsageSummary::from_cli(&json!({"weekly": {"usedPercent": 140}})).unwrap();
        assert_eq!(
            (spent.used_percent, spent.remaining_percent),
            (Some(100), Some(0))
        );
    }

    #[test]
    fn unknown_credit_shapes_are_left_out_and_zero_is_not_shown() {
        for value in [json!({"balance": 3}), json!([1]), json!("many"), json!(-2)] {
            let reply = json!({"plan": {}, "addOnCredits": value});
            assert_eq!(
                AsideUsageSummary::from_cli(&reply).unwrap().add_on_credits,
                None,
                "{reply}"
            );
        }
        let none_left = AsideUsageSummary::from_cli(
            &json!({"plan": {}, "weekly": {"remainingPercent": 0}, "addOnCredits": 0}),
        )
        .unwrap();
        assert_eq!(none_left.status_label().as_deref(), Some("0%"));
    }

    #[test]
    fn a_reply_without_plan_or_allowance_proves_no_account() {
        for reply in [json!({}), json!("ok"), json!({"error": {"code": 5}})] {
            assert!(AsideUsageSummary::from_cli(&reply).is_err(), "{reply}");
        }
        // Aside answers null for an account without a paid plan.
        assert!(AsideUsageSummary::from_cli(&json!({"plan": null, "weekly": null})).is_ok());
    }
}
