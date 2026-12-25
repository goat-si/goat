//! `provider.list { compact: true }`: what a coordinator needs to pick a provider, model and effort for a
//! new thread, in a few KB for a whole fleet. Hosts share a record only when it is the same for each.
//!
//! It reads only the finished rows of the full answer, which are already redacted and masked, and keeps
//! ids, model ids and effort values. Accounts, credits, constraints and capability manifests stay out.

use serde_json::{Map, Value, json};

/// Models named per provider. `moreModels` counts the rest.
const MODELS_SHOWN: usize = 12;
/// This machine, as every `host` argument names it.
const LOCAL: &str = "local";
/// Every machine that answered.
const EVERY_HOST: &str = "*";

const NOTE: &str = "Usable providers only; notReady maps the others to their hosts. hosts [\"*\"] is every entry of answeredHosts. moreModels counts models left out: use search, or host without compact.";

/// One machine's rows of the full answer.
pub(super) struct HostRows<'a> {
    pub host: String,
    pub providers: &'a [Value],
}

/// The compact form of a full answer. `own_id` is this machine's id, `searched` whether the caller gave a
/// search (then a provider with no match is left out), `worker` whether the caller may not start children.
pub(super) fn compact(full: &Value, searched: bool, worker: bool) -> Value {
    let mut errors = Vec::new();
    let rows: Vec<HostRows<'_>> = match full.get("machines").and_then(Value::as_array) {
        Some(machines) => {
            let labels = host_labels(machines);
            let mut rows = Vec::new();
            for (machine, host) in machines.iter().zip(labels) {
                match machine.get("providers").and_then(Value::as_array) {
                    Some(providers) => rows.push(HostRows { host, providers }),
                    None => errors.push(json!({ "host": host, "reason": machine["reason"] })),
                }
            }
            rows
        }
        None => vec![HostRows {
            host: full
                .get("machine")
                .and_then(|machine| machine["nodeId"].as_str())
                .unwrap_or(LOCAL)
                .to_owned(),
            providers: full
                .get("providers")
                .and_then(Value::as_array)
                .map_or(&[], Vec::as_slice),
        }],
    };

    let mut out = Map::new();
    out.insert("compact".into(), json!(true));
    for key in ["inheritedProviderInstanceId", "inheritedModel"] {
        if let Some(value) = full.get(key).filter(|v| !v.is_null()) {
            out.insert(key.into(), value.clone());
        }
    }
    let hosts: Vec<&str> = rows.iter().map(|r| r.host.as_str()).collect();
    out.insert("answeredHosts".into(), json!(hosts));
    let (providers, not_ready) = group(&rows, searched, worker);
    out.insert("providers".into(), Value::Array(providers));
    if !not_ready.is_empty() {
        out.insert("notReady".into(), Value::Object(not_ready));
    }
    if !errors.is_empty() {
        out.insert("errors".into(), Value::Array(errors));
    }
    out.insert("note".into(), json!(NOTE));
    Value::Object(out)
}

/// One provider instance as every host in `hosts` has it.
struct Group {
    id: String,
    driver: String,
    models: Vec<Value>,
    more: usize,
    hosts: Vec<String>,
    /// The hosts whose account takes no work now unless the work names it (cooling down or closed).
    closed: Vec<String>,
}

fn group(rows: &[HostRows<'_>], searched: bool, worker: bool) -> (Vec<Value>, Map<String, Value>) {
    let mut groups: Vec<Group> = Vec::new();
    let mut not_ready: Vec<(String, Vec<String>)> = Vec::new();
    for row in rows {
        for provider in row.providers {
            let (Some(id), Some(driver)) = (
                provider["providerInstanceId"].as_str(),
                provider["driverKind"].as_str(),
            ) else {
                continue;
            };
            if !ready(provider, worker) {
                match not_ready.iter_mut().find(|(known, _)| known == id) {
                    Some((_, hosts)) => hosts.push(row.host.clone()),
                    None => not_ready.push((id.to_owned(), vec![row.host.clone()])),
                }
                continue;
            }
            let (models, more) = models(provider);
            if searched && models.is_empty() {
                continue;
            }
            let same = groups.iter().position(|g| {
                g.id == id && g.driver == driver && g.models == models && g.more == more
            });
            let at = same.unwrap_or_else(|| {
                groups.push(Group {
                    id: id.to_owned(),
                    driver: driver.to_owned(),
                    models,
                    more,
                    hosts: Vec::new(),
                    closed: Vec::new(),
                });
                groups.len() - 1
            });
            groups[at].hosts.push(row.host.clone());
            if matches!(
                provider["accountHealth"]["status"].as_str(),
                Some("cooldown" | "closed")
            ) {
                groups[at].closed.push(row.host.clone());
            }
        }
    }
    let shown = |hosts: Vec<String>| {
        if rows.len() > 1 && hosts.len() == rows.len() {
            json!([EVERY_HOST])
        } else {
            json!(hosts)
        }
    };
    let providers = groups
        .into_iter()
        .map(|g| {
            let mut out = Map::new();
            out.insert("providerInstanceId".into(), json!(g.id));
            out.insert("driver".into(), json!(g.driver));
            out.insert("hosts".into(), shown(g.hosts));
            out.insert("models".into(), Value::Array(g.models));
            if g.more > 0 {
                out.insert("moreModels".into(), json!(g.more));
            }
            if !g.closed.is_empty() {
                out.insert("closedOn".into(), shown(g.closed));
            }
            Value::Object(out)
        })
        .collect();
    let not_ready = not_ready
        .into_iter()
        .map(|(id, hosts)| (id, shown(hosts)))
        .collect();
    (providers, not_ready)
}

/// Whether new work can start on the provider: on, installed, ready, signed in and not paused. The full
/// row's own verdict counts too (it knows this machine's policy), except for a worker, whose rows all say no
/// because a worker starts no children.
fn ready(provider: &Value, worker: bool) -> bool {
    provider["enabled"] == true
        && provider["installed"] == true
        && provider["status"] == "ready"
        && matches!(
            provider["loginState"].as_str(),
            Some("signed_in" | "api_key")
        )
        && provider["paused"] != true
        && (worker || provider["canRunChildTask"] == true)
}

/// The first [MODELS_SHOWN] model ids, those with the same effort choices together, the default model
/// first; and how many models are left out.
fn models(provider: &Value) -> (Vec<Value>, usize) {
    let listed = provider["models"].as_array().map_or(&[][..], Vec::as_slice);
    let mut ordered: Vec<&Value> = listed.iter().collect();
    ordered.sort_by_key(|m| m["isDefault"] != true);
    let mut sets: Vec<(Map<String, Value>, Vec<&str>)> = Vec::new();
    for model in ordered.iter().take(MODELS_SHOWN) {
        let Some(id) = model["id"].as_str() else {
            continue;
        };
        let effort = effort(model);
        match sets.iter_mut().find(|(known, _)| *known == effort) {
            Some((_, ids)) => ids.push(id),
            None => sets.push((effort, vec![id])),
        }
    }
    let shown: usize = sets.iter().map(|(_, ids)| ids.len()).sum();
    let omitted = provider["omittedModels"].as_u64().unwrap_or(0);
    let more = usize::try_from(omitted).unwrap_or(usize::MAX);
    let sets = sets
        .into_iter()
        .map(|(effort, ids)| {
            let mut set = Map::new();
            set.insert("ids".into(), json!(ids));
            if !effort.is_empty() {
                set.insert("options".into(), Value::Object(effort));
            }
            Value::Object(set)
        })
        .collect();
    (sets, more.saturating_add(listed.len() - shown))
}

/// The reasoning options of a model as `{option id: values}`, ready for modelSelection.options.
fn effort(model: &Value) -> Map<String, Value> {
    model["options"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|option| {
            let id = option["id"].as_str()?;
            let name = id.to_ascii_lowercase();
            let is_effort = option["role"] == "reasoning"
                || ["effort", "thought", "think", "reasoning"]
                    .iter()
                    .any(|word| name.contains(word));
            is_effort.then(|| (id.to_owned(), option["values"].clone()))
        })
        .collect()
}

/// The names of the machines of an allHosts answer, this machine (always first) as "local".
fn host_labels(machines: &[Value]) -> Vec<String> {
    let names: Vec<&str> = machines
        .iter()
        .filter_map(|m| m["machine"]["name"].as_str())
        .collect();
    machines
        .iter()
        .enumerate()
        .map(|(i, row)| match i {
            0 => LOCAL.to_owned(),
            _ => routable(&row["machine"], &names),
        })
        .collect()
}

/// The machine's name when a `host` argument finds the machine by it: not blank, not masked, not
/// "local" and not the name of another machine in `names`. Its id otherwise.
fn routable(machine: &Value, names: &[&str]) -> String {
    let name = machine["name"].as_str().unwrap_or_default();
    let same = names
        .iter()
        .filter(|other| other.eq_ignore_ascii_case(name))
        .count();
    let by_name = !name.trim().is_empty()
        && !name.contains('\u{2022}')
        && !name.eq_ignore_ascii_case(LOCAL)
        && same <= 1;
    if by_name {
        name.to_owned()
    } else {
        machine["nodeId"].as_str().unwrap_or(name).to_owned()
    }
}

#[cfg(test)]
#[path = "provider_list_compact_tests.rs"]
mod tests;
