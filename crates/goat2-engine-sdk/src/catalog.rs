//! Skills and slash commands an engine's probe reports, shaped as GOAT 1's provider status carried
//! them (v1 `packages/contracts/src/server.ts:131-156` @ `916b5ccc1b2`: `ServerProviderSlashCommand`,
//! `ServerProviderSkill`). goat2-contracts has no probe fields for them yet, so
//! [HelperFactory::probe_instance_with_catalog](crate::HelperFactory::probe_instance_with_catalog) and
//! [PiFactory::probe_instance_with_catalog](crate::PiFactory::probe_instance_with_catalog) return them
//! beside the probe. Once `ProviderProbeResult` has `skills` / `slashCommands`, the factories'
//! `probe_instance_full` sets them from [ProbeCatalogUpdate::Listed].
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// v1 `ServerProviderSlashCommandInput`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlashCommandInput {
    pub hint: String,
}

/// v1 `ServerProviderSlashCommand`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSlashCommand {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<SlashCommandInput>,
}

/// v1 `ServerProviderSkill`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSkill {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short_description: Option<String>,
    /// Claude `disable-model-invocation`: only users can invoke.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_invocation_only: Option<bool>,
    /// Claude `user-invocable: false`: only agents can invoke.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_invocable: Option<bool>,
}

/// The lists one probe found.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeCatalog {
    pub skills: Vec<ProviderSkill>,
    pub slash_commands: Vec<ProviderSlashCommand>,
}

/// What one probe says about the lists (as goat2_engine_api::ProbeUsageUpdate does for usage).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeCatalogUpdate {
    /// The engine reported none (an error result, or no lists for this engine): keep what is shown.
    Unchanged,
    /// The machine lists, or the folder's when the probe named a folder.
    Listed(ProbeCatalog),
    /// The folder read failed (a message without secrets). Keep that folder's previous lists: v1
    /// failed the workspace snapshot instead of replacing it with an empty one (pi/status.ts:343).
    Failed(String),
}

impl ProbeCatalogUpdate {
    /// Takes `skills`, `slashCommands` and `catalogError` out of an engine-helper probe answer
    /// (apps/engine-helper/PROTOCOL.md), so the rest decodes as `ProviderProbeResult`.
    pub(crate) fn take_from(answer: &mut Map<String, Value>) -> Result<Self, String> {
        let mut take = |key: &str| answer.remove(key).filter(|value| !value.is_null());
        let (skills, commands, error) =
            (take("skills"), take("slashCommands"), take("catalogError"));
        if let Some(error) = error {
            return error
                .as_str()
                .map(|message| Self::Failed(message.to_owned()))
                .ok_or_else(|| "catalogError is not a string".to_owned());
        }
        if skills.is_none() && commands.is_none() {
            return Ok(Self::Unchanged);
        }
        Ok(Self::Listed(ProbeCatalog {
            skills: decode(skills)?,
            slash_commands: decode(commands)?,
        }))
    }
}

fn decode<T: serde::de::DeserializeOwned>(value: Option<Value>) -> Result<Vec<T>, String> {
    match value {
        Some(value) => serde_json::from_value(value).map_err(|error| error.to_string()),
        None => Ok(Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn take(answer: Value) -> (Result<ProbeCatalogUpdate, String>, Value) {
        let Value::Object(mut map) = answer else {
            panic!("object")
        };
        let update = ProbeCatalogUpdate::take_from(&mut map);
        (update, Value::Object(map))
    }

    #[test]
    fn helper_answer_lists_decode_in_the_v1_shape_and_leave_the_probe_fields() {
        let (update, rest) = take(
            json!({"status":"ready","skills":[{"name":"a","path":"/a/SKILL.md","enabled":true,"scope":"project","displayName":"A","userInvocationOnly":true}],"slashCommands":[{"name":"compact","input":{"hint":"Optional instructions"}}]}),
        );
        assert_eq!(rest, json!({"status":"ready"}));
        let ProbeCatalogUpdate::Listed(catalog) = update.unwrap() else {
            panic!("listed")
        };
        assert_eq!(
            serde_json::to_value(&catalog).unwrap(),
            json!({"skills":[{"name":"a","path":"/a/SKILL.md","enabled":true,"scope":"project","displayName":"A","userInvocationOnly":true}],"slashCommands":[{"name":"compact","input":{"hint":"Optional instructions"}}]})
        );
    }

    #[test]
    fn absent_lists_are_unchanged_a_folder_error_is_failed_and_bad_shapes_are_errors() {
        assert_eq!(
            take(json!({"status":"error"})).0,
            Ok(ProbeCatalogUpdate::Unchanged)
        );
        assert_eq!(
            take(json!({"skills":null,"slashCommands":null})).0,
            Ok(ProbeCatalogUpdate::Unchanged)
        );
        assert_eq!(
            take(json!({"skills":[],"catalogError":"Failed to discover Cursor skills for '/w'"})),
            (
                Ok(ProbeCatalogUpdate::Failed(
                    "Failed to discover Cursor skills for '/w'".into()
                )),
                json!({})
            )
        );
        assert!(take(json!({"catalogError":1})).0.is_err());
        assert!(
            take(json!({"skills":[{"name":"no path","enabled":true}]}))
                .0
                .is_err()
        );
        assert_eq!(
            take(json!({"slashCommands":[]})).0,
            Ok(ProbeCatalogUpdate::Listed(ProbeCatalog::default()))
        );
    }
}
