//! What a start asks for: the model, and the saved environment that decides the operating system.

use std::collections::BTreeSet;

use goat2_contracts::{CloudAgentModel, CloudAgentSpawnRequest};
use serde_json::{Value, json};
use url::form_urlencoded::byte_serialize;

use super::state::repository;
use super::{ASK, Api, plain};
use crate::cloud::repos::Repository;
use crate::drivers::{DriverCall, DriverError};

/// Environments whose configuration is read to learn their platform.
const MAX_ENVIRONMENTS: usize = 10;

fn refused(text: impl Into<String>) -> DriverError {
    DriverError::Refused(text.into())
}

fn encoded(text: &str) -> String {
    byte_serialize(text.as_bytes()).collect()
}

fn items(answer: &Value) -> impl Iterator<Item = &Value> {
    answer["items"].as_array().into_iter().flatten()
}

/// The operating system in GOAT's words. None when the environment reads its configuration from a file in a repository.
async fn system(
    api: &dyn Api,
    call: &DriverCall<'_>,
    environment: &Value,
) -> Result<Option<String>, DriverError> {
    let id = environment["id"].as_str().filter(|id| plain(id));
    let (Some(id), true) = (id, environment["repoFile"].is_null()) else {
        return Ok(None);
    };
    let path = format!("/environments/{id}");
    let full = api.ask(call, &path, None, ASK).await;
    let full = full.map_err(|failed| failed.error)?;
    let configuration = full["environmentJson"].as_str().unwrap_or("{}");
    let Ok(configuration) = serde_json::from_str::<Value>(configuration) else {
        return Ok(None);
    };
    Ok(Some(match configuration["platform"].as_str() {
        None | Some("ubuntu") => "linux".to_owned(),
        Some(other) => other.to_owned(),
    }))
}

/// The name of the saved environment to start in. None: Grok's own machine for the repositories.
///
/// The API takes no operating system. It is a setting of an environment, and a start that names one cannot name repositories, so the
/// environment has to hold exactly the asked ones.
async fn environment(
    api: &dyn Api,
    call: &DriverCall<'_>,
    input: &CloudAgentSpawnRequest,
    repos: &[Repository],
) -> Result<Option<String>, DriverError> {
    let wanted: BTreeSet<String> = repos.iter().map(|repo| repo.key().to_lowercase()).collect();
    let holds_wanted = |environment: &Value| {
        let held = environment["repos"].as_array().into_iter().flatten();
        let held: Option<BTreeSet<_>> = held
            .map(|repo| repository(repo["url"].as_str().unwrap_or_default()))
            .collect();
        held.is_some_and(|held| held == wanted)
    };
    let filter = match (&input.vm_preset, &input.operating_system) {
        (Some(name), _) => format!("query={}", encoded(name)),
        (None, Some(_)) => (wanted.iter())
            .map(|repo| format!("repo={}", encoded(repo)))
            .collect::<Vec<_>>()
            .join("&"),
        (None, None) => return Ok(None),
    };
    let path = format!("/environments?limit=100&{filter}");
    let list = api.ask(call, &path, None, ASK).await;
    let list = list.map_err(|failed| failed.error)?;
    let system_wanted = input.operating_system.as_deref();
    if let Some(name) = &input.vm_preset {
        let named: Vec<_> = items(&list)
            .filter(|found| found["name"] == json!(name))
            .collect();
        let [found] = named[..] else {
            return Err(refused(format!(
                "Grok has {} environment named {name}, so nothing was started.",
                if named.is_empty() {
                    "no"
                } else {
                    "more than one"
                }
            )));
        };
        if !holds_wanted(found) {
            return Err(refused(format!(
                "The environment {name} holds other repositories than this start, so nothing was started."
            )));
        }
        if let Some(wanted) = system_wanted {
            let has = system(api, call, found).await?;
            if has.as_deref() != Some(wanted) {
                return Err(refused(format!(
                    "The environment {name} is not known to run {wanted}, so nothing was started."
                )));
            }
        }
        return Ok(Some(name.clone()));
    }
    let wanted_system = system_wanted.unwrap_or("linux");
    let mut other_system = false;
    let fitting = items(&list).filter(|found| holds_wanted(found));
    for found in fitting.take(MAX_ENVIRONMENTS) {
        let has = system(api, call, found).await?;
        let name = found["name"].as_str().filter(|name| !name.is_empty());
        if has.as_deref() == Some(wanted_system)
            && let Some(name) = name
        {
            return Ok(Some(name.to_owned()));
        }
        other_system |= has.as_deref() != Some("linux");
    }
    // Grok runs Linux unless a saved environment of the repositories says otherwise.
    if wanted_system == "linux" && !other_system {
        return Ok(None);
    }
    Err(refused(format!(
        "Grok has no saved environment with {wanted_system} for exactly these repositories. Create one on Grok's dashboard, then start again."
    )))
}

/// The parameter of a model that sets its effort, and the values it takes. Each model names it for itself.
fn levels(model: &Value) -> Option<(&Value, Vec<&str>)> {
    let mut parameters = model["parameters"].as_array()?.iter();
    let found = parameters.find(|parameter| {
        let id = parameter["id"].as_str().unwrap_or_default().to_lowercase();
        id.contains("effort") || id.contains("reasoning")
    })?;
    let values = found["values"].as_array().into_iter().flatten();
    let values = values.filter_map(|value| value["value"].as_str());
    Some((&found["id"], values.collect()))
}

/// The models of the API's list, as a start can name them.
pub(super) fn models(list: &Value) -> Vec<CloudAgentModel> {
    let named = items(list).filter_map(|model| {
        let id = model["id"].as_str().filter(|id| !id.is_empty())?;
        let efforts = levels(model).map(|(_, values)| values).unwrap_or_default();
        Some(CloudAgentModel {
            id: id.to_owned(),
            label: model["displayName"].as_str().map(str::to_owned),
            efforts: efforts.into_iter().map(str::to_owned).collect(),
        })
    });
    named.collect()
}

/// A model with the asked effort, which the API takes as a parameter that each model names for itself.
async fn model(
    api: &dyn Api,
    call: &DriverCall<'_>,
    input: &CloudAgentSpawnRequest,
) -> Result<Option<Value>, DriverError> {
    let Some(effort) = &input.effort else {
        return Ok((input.model.as_ref()).map(|id| json!({ "id": id })));
    };
    let Some(id) = &input.model else {
        return Err(refused("Choose a model for this effort."));
    };
    let list = api.ask(call, "/models", None, ASK).await;
    let list = list.map_err(|failed| failed.error)?;
    let mut models = items(&list);
    let found = models.find(|model| {
        let mut aliases = model["aliases"].as_array().into_iter().flatten();
        model["id"] == json!(id) || aliases.any(|alias| alias == &json!(id))
    });
    call.learn_models(self::models(&list));
    let (parameter, offered) = found.and_then(levels).unwrap_or((&Value::Null, Vec::new()));
    match offered.contains(&effort.as_str()) {
        true => Ok(Some(
            json!({ "id": id, "params": [{ "id": parameter, "value": effort }] }),
        )),
        false if offered.is_empty() => Err(refused(format!(
            "Grok offers no effort levels for {id}, so nothing was started."
        ))),
        false => Err(refused(format!(
            "Grok offers {} for {id}, so nothing was started.",
            offered.join(", ")
        ))),
    }
}

/// The request that creates the agent with the id GOAT chose.
pub(super) async fn body(
    api: &dyn Api,
    call: &DriverCall<'_>,
    input: &CloudAgentSpawnRequest,
    repos: &[Repository],
    id: &str,
) -> Result<Value, DriverError> {
    let mut body = json!({ "agentId": id, "prompt": { "text": input.prompt } });
    if let Some(model) = model(api, call, input).await? {
        body["model"] = model;
    }
    if let Some(title) = &input.title {
        body["name"] = json!(title.chars().take(100).collect::<String>());
    }
    if let Some(name) = environment(api, call, input, repos).await? {
        if repos.iter().any(|repo| repo.branch.is_some()) {
            return Err(refused(
                "A saved Grok environment starts from its own branch. Start without a branch, or without the environment.",
            ));
        }
        body["env"] = json!({ "type": "cloud", "name": name });
    } else if !repos.is_empty() {
        let repo = |repo: &Repository| {
            let mut entry = json!({ "url": format!("https://{}", repo.key()) });
            if let Some(branch) = &repo.branch {
                entry["startingRef"] = json!(branch);
            }
            entry
        };
        body["repos"] = repos.iter().map(repo).collect();
    }
    Ok(body)
}
