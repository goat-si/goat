//! A request for a secret as the apps show it: what is asked for, and the saved items that fit. It never holds a value.

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Canonical secret request metadata (value-free: never holds secret bytes).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedRequestSecret {
    pub label: String,
    pub reason: Option<String>,
    pub placeholder: Option<String>,
    pub kind: Option<String>,
    /// What the Vault would save the answer as.
    #[serde(default)]
    pub item_kind: ProjectedSecretItemKind,
    /// The site the value may be filled into.
    #[serde(default)]
    pub origin: Option<String>,
    /// Saved items the person can pick. The host sends them only with its `open_secret_intake` reply.
    #[serde(default)]
    pub vault_choices: Vec<ProjectedVaultChoice>,
    /// The name of the saved card, when just one fits a card request.
    #[serde(default)]
    pub card_summary: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectedSecretItemKind {
    Login,
    PaymentCard,
    TotpOnly,
    #[default]
    Secret,
}

/// A saved item without its value.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedVaultChoice {
    pub id: String,
    pub name: String,
    pub origin: Option<String>,
    pub username: Option<String>,
    pub provider: String,
}

const MAX_VAULT_CHOICES: usize = 20;

impl ProjectedRequestSecret {
    /// Adds the saved items of the host's `open_secret_intake` reply. Without its sandbox the host refuses all of them.
    pub fn add_intake(&mut self, reply: &serde_json::Map<String, Value>) {
        self.vault_choices.clear();
        let choices = reply.get("vaultChoices").and_then(Value::as_array);
        if reply.get("vaultSkip").and_then(Value::as_str) != Some("sandbox_bypass") {
            for choice in choices.into_iter().flatten().filter_map(parse_vault_choice) {
                let is_known = |kept: &ProjectedVaultChoice| {
                    (&kept.id, &kept.provider) == (&choice.id, &choice.provider)
                };
                if self.vault_choices.len() < MAX_VAULT_CHOICES
                    && !self.vault_choices.iter().any(is_known)
                {
                    self.vault_choices.push(choice);
                }
            }
        }
        self.card_summary = match self.vault_choices.as_slice() {
            [card] if self.item_kind == ProjectedSecretItemKind::PaymentCard => {
                Some(card.name.clone())
            }
            _ => None,
        };
    }
}

/// Copies the known fields only, so that a host mistake cannot carry a value into a view.
fn parse_vault_choice(raw: &Value) -> Option<ProjectedVaultChoice> {
    let text = |key: &str| {
        let value = raw.get(key)?.as_str()?.trim();
        (!value.is_empty()).then(|| value.to_owned())
    };
    Some(ProjectedVaultChoice {
        id: text("id")?,
        name: text("name")?,
        origin: text("origin"),
        username: text("username"),
        provider: text("provider").unwrap_or_else(|| "local_vault".to_owned()),
    })
}

/// Without names, which are personal, and the id, which can be a whole 1Password reference.
impl fmt::Debug for ProjectedVaultChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProjectedVaultChoice")
            .field("provider", &self.provider)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for ProjectedRequestSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProjectedRequestSecret")
            .field("item_kind", &self.item_kind)
            .field("vault_choices", &self.vault_choices)
            .finish_non_exhaustive()
    }
}

pub(crate) fn parse_secret(val: Option<&Value>) -> Option<ProjectedRequestSecret> {
    let obj = val?.as_object()?;
    let label = obj
        .get("label")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    Some(ProjectedRequestSecret {
        label,
        reason: obj.get("reason").and_then(Value::as_str).map(str::to_owned),
        placeholder: obj
            .get("placeholder")
            .and_then(Value::as_str)
            .map(str::to_owned),
        kind: obj.get("kind").and_then(Value::as_str).map(str::to_owned),
        item_kind: match obj.get("kind").and_then(Value::as_str) {
            Some("login") => ProjectedSecretItemKind::Login,
            Some("card") => ProjectedSecretItemKind::PaymentCard,
            Some("code") => ProjectedSecretItemKind::TotpOnly,
            _ => ProjectedSecretItemKind::Secret,
        },
        origin: obj
            .get("siteOrigin")
            .and_then(Value::as_str)
            .map(str::to_owned),
        vault_choices: Vec::new(),
        card_summary: None,
    })
}

/// A secret request with the saved items of the host's `open_secret_intake` reply, when it is there. None when either is
/// no JSON object.
pub fn project_request_secret(
    secret_json: &str,
    intake_json: Option<&str>,
) -> Option<ProjectedRequestSecret> {
    let mut secret = parse_secret(serde_json::from_str(secret_json).ok().as_ref())?;
    if let Some(reply) = intake_json {
        secret.add_intake(serde_json::from_str::<Value>(reply).ok()?.as_object()?);
    }
    Some(secret)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_secret_request_lists_saved_items_without_their_values() {
        let request = json!({"kind": "card", "label": "Card", "reason": "r", "siteOrigin": "https://shop.example"});
        let card = json!({"id": "v1", "name": "Work Visa", "value": "4242"});
        let project = |reply: Value| {
            project_request_secret(&request.to_string(), Some(&reply.to_string())).unwrap()
        };
        let one = project(json!({"vaultChoices": [card, card, {"id": " ", "name": "x"}]}));
        assert_eq!(one.item_kind, ProjectedSecretItemKind::PaymentCard);
        assert_eq!(one.origin.as_deref(), Some("https://shop.example"));
        assert_eq!(one.card_summary.as_deref(), Some("Work Visa"));
        assert_eq!(one.vault_choices.len(), 1);
        assert_eq!(one.vault_choices[0].provider, "local_vault");
        assert!(!serde_json::to_string(&one).unwrap().contains("4242"));
        assert!(!format!("{one:?}").contains("Visa"));
        let many: Vec<_> = (0..30)
            .map(|n| json!({"id": n.to_string(), "name": "x"}))
            .collect();
        let many = project(json!({"vaultChoices": many}));
        assert_eq!((many.vault_choices.len(), many.card_summary), (20, None));
        let off = project(json!({"vaultChoices": [card], "vaultSkip": "sandbox_bypass"}));
        assert_eq!((off.vault_choices, off.card_summary), (vec![], None));
    }
}
