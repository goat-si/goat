//! The start of a Devin session. Everything is checked while the session is pending, and its id is stored before the message that makes it
//! work.

use std::collections::BTreeSet;
use std::time::Duration;

use goat2_contracts::{CloudAgentLifecycle as Lifecycle, CloudAgentModel, CloudAgentSpawnRequest};
use serde_json::{Value, json};
use tokio::time::Instant;

use super::acp::{Acp, Failure, Line};
use super::{Fate, MARGIN, Options, PAUSE, say, set_limit, stop};
use crate::cloud::record::SessionRecord;
use crate::cloud::repos::Repository;
use crate::drivers::{DriverCall, DriverError, SessionUpdate};

/// The least time left when the message is sent.
const START_TIME: Duration = Duration::from_secs(5);
/// The same with a limit, which Devin takes only once the session works.
const LIMITED_START_TIME: Duration = Duration::from_secs(10);
/// For the limit, and for the stop when it fails. Goes on after the request.
const LIMIT_TIME: Duration = Duration::from_secs(15);
const STOP_TIME: Duration = Duration::from_secs(15);
/// One try to set the limit.
const LIMIT_TRY: Duration = Duration::from_secs(5);

/// Options with a meaning of their own. Any other one can be a machine size.
const NAMED: [&str; 5] = [
    "org_id",
    "repos",
    "persona_slug",
    "devin_version",
    "platform",
];

pub(super) fn full_name(repo: &Repository) -> String {
    format!("{}/{}", repo.owner(), repo.name())
}

/// A new session that costs nothing and is not listed before its first message.
pub(super) async fn pending(
    acp: &mut Acp,
    until: Instant,
) -> Result<(String, Options), DriverError> {
    let params = json!({ "cwd": "/", "mcpServers": [] });
    let session = acp.call("session/new", params, until).await;
    let session = session.map_err(Failure::harmless)?;
    let id = session["sessionId"].as_str().unwrap_or_default().to_owned();
    if id.is_empty() {
        return Err(DriverError::Refused("Devin named no session.".into()));
    }
    Ok((id, options(session)))
}

fn options(mut answer: Value) -> Options {
    match answer["configOptions"].take() {
        Value::Array(options) => Options(options),
        _ => Options(Vec::new()),
    }
}

async fn set(
    acp: &mut Acp,
    session: &str,
    option: &str,
    value: &str,
    until: Instant,
) -> Result<Options, DriverError> {
    let params = json!({ "sessionId": session, "configId": option, "value": value });
    let answer = acp.call("session/set_config_option", params, until).await;
    answer.map(options).map_err(Failure::harmless)
}

/// Sets an option and makes sure that Devin took it.
async fn choose(
    acp: &mut Acp,
    session: &str,
    option: &str,
    value: &str,
    until: Instant,
) -> Result<Options, DriverError> {
    let now = set(acp, session, option, value, until).await?;
    if now.current(option).as_deref() == Some(value) {
        return Ok(now);
    }
    Err(DriverError::Refused(format!(
        "Devin did not take {value}, so nothing was started."
    )))
}

/// Refuses when Devin left out a repository. It does that without a word when it cannot reach one.
fn all_taken(options: &Options, names: &[String]) -> Result<(), DriverError> {
    let taken = options.current("repos").unwrap_or_default().to_lowercase();
    let taken: BTreeSet<&str> = taken.split(',').map(str::trim).collect();
    let missing: Vec<_> = (names.iter())
        .filter(|name| !taken.contains(name.to_lowercase().as_str()))
        .map(String::as_str)
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    Err(DriverError::AccessRefused(format!(
        "Devin cannot reach {}, so nothing was started.",
        missing.join(", ")
    )))
}

fn meta<'a>(value: &'a Value, name: &str) -> Option<&'a str> {
    value["_meta"][format!("cognition.ai/{name}")].as_str()
}

fn values(option: &Value) -> impl Iterator<Item = &Value> {
    option["options"].as_array().into_iter().flatten()
}

/// The name of a model without the level at its end, as in "Name (High)".
fn without_level<'a>(name: &'a str, level: &str) -> Option<&'a str> {
    let name = name.trim_end_matches(')');
    let at = name.len().checked_sub(level.len())?;
    let same = name.get(at..)?.eq_ignore_ascii_case(level);
    let rest = name[..at].trim_end_matches([' ', '(', '-', ':']);
    (same && !rest.is_empty()).then_some(rest)
}

/// The models Devin offers this account. The variants of a group are one model with an effort level each, as [with_effort] reads
/// them. The model's id is the variant that a start without an effort gets: the account's current one, or the first.
pub(super) fn models(options: &Options) -> Vec<CloudAgentModel> {
    let current = options.current("devin_version");
    let offered = || {
        let values = options.option("devin_version").into_iter().flat_map(values);
        values
            .filter_map(|value| Some((value, value["value"].as_str().filter(|id| !id.is_empty())?)))
    };
    let mut done = BTreeSet::new();
    let mut models = Vec::new();
    for (value, id) in offered() {
        let group = meta(value, "group");
        let variants: Vec<_> = offered()
            .filter(|(value, _)| group.is_some() && meta(value, "group") == group)
            .filter_map(|(value, id)| Some((id, meta(value, "groupLabel")?)))
            .collect();
        let (Some(group), Some(level), true) =
            (group, meta(value, "groupLabel"), variants.len() > 1)
        else {
            models.push(CloudAgentModel {
                id: id.to_owned(),
                label: value["name"].as_str().map(str::to_owned),
                efforts: Vec::new(),
            });
            continue;
        };
        if !done.insert(group) {
            continue;
        }
        let name = value["name"]
            .as_str()
            .and_then(|name| without_level(name, level));
        let now = variants
            .iter()
            .find(|(id, _)| Some(*id) == current.as_deref());
        models.push(CloudAgentModel {
            id: now.map_or(id, |(id, _)| id).to_owned(),
            label: Some(name.unwrap_or(group).to_owned()),
            efforts: variants
                .iter()
                .map(|(_, level)| (*level).to_owned())
                .collect(),
        });
    }
    models
}

/// The variant of a model with the asked effort. Devin lists each as a model of one group.
fn with_effort(
    options: &Options,
    model: Option<&str>,
    effort: &str,
) -> Result<String, DriverError> {
    let current = options.current("devin_version");
    let model = model.or(current.as_deref()).unwrap_or_default();
    let models = || options.option("devin_version").into_iter().flat_map(values);
    let group = models()
        .find(|value| value["value"] == model)
        .and_then(|value| meta(value, "group"));
    let variants = || models().filter(|value| group.is_some() && meta(value, "group") == group);
    let wanted = variants().find(|value| {
        meta(value, "groupLabel").is_some_and(|label| label.eq_ignore_ascii_case(effort))
    });
    if let Some(value) = wanted.and_then(|value| value["value"].as_str()) {
        return Ok(value.to_owned());
    }
    let offered: Vec<_> = variants()
        .filter_map(|value| meta(value, "groupLabel"))
        .collect();
    Err(DriverError::Refused(if offered.is_empty() {
        format!("Devin offers no effort levels for {model}, so nothing was started.")
    } else {
        format!(
            "Devin offers {} for {model}, so nothing was started.",
            offered.join(", ")
        )
    }))
}

/// The option and value of a machine size or GPU, by its value or name.
fn machine<'a>(options: &'a Options, size: &str) -> Result<(&'a str, &'a str), DriverError> {
    let sizes = || {
        let machines = options
            .0
            .iter()
            .filter(|option| option["id"].as_str().is_some_and(|id| !NAMED.contains(&id)));
        machines.flat_map(|option| values(option).map(move |value| (option, value)))
    };
    let is = |text: &Value| {
        text.as_str()
            .is_some_and(|text| text.eq_ignore_ascii_case(size))
    };
    let found = sizes().find(|(_, value)| is(&value["value"]) || is(&value["name"]));
    if let Some((option, value)) = found
        && let (Some(option), Some(value)) = (option["id"].as_str(), value["value"].as_str())
    {
        return Ok((option, value));
    }
    let offered: Vec<_> = sizes()
        .filter_map(|(_, value)| value["name"].as_str())
        .collect();
    Err(DriverError::Refused(if offered.is_empty() {
        format!(
            "Devin offers this account no machine sizes, so {size} cannot be used and nothing was started."
        )
    } else {
        format!(
            "Devin offers {}, so nothing was started.",
            offered.join(", ")
        )
    }))
}

/// Devin has no option for a branch, so the message asks for it.
fn message(input: &CloudAgentSpawnRequest, repos: &[Repository]) -> String {
    let branch = |repo: &Repository| {
        let branch = repo.branch.as_deref()?;
        Some(format!(
            "Start from branch {branch} of {}.\n",
            full_name(repo)
        ))
    };
    let mut text: String = repos.iter().filter_map(branch).collect();
    if !text.is_empty() {
        text.push('\n');
    }
    text + &input.prompt
}

pub(super) async fn start(
    call: &DriverCall<'_>,
    line: Box<dyn Line>,
    mut acp: Acp,
    input: &CloudAgentSpawnRequest,
    repos: &[Repository],
    limit: Option<u32>,
) -> Result<SessionUpdate, DriverError> {
    let until = call.deadline;
    let (id, options) = pending(&mut acp, until).await?;
    call.learn_models(models(&options));
    let names: Vec<String> = repos.iter().map(full_name).collect();
    // What Devin says after the last choice.
    let mut now = None;
    if !names.is_empty() {
        let taken = set(&mut acp, &id, "repos", &names.join(","), until).await?;
        all_taken(&taken, &names)?;
    }
    let model = match &input.effort {
        Some(effort) => Some(with_effort(&options, input.model.as_deref(), effort)?),
        None => input.model.clone(),
    };
    if let Some(model) = &model {
        now = Some(choose(&mut acp, &id, "devin_version", model, until).await?);
    }
    if let Some(system) = &input.operating_system {
        now = Some(choose(&mut acp, &id, "platform", system, until).await?);
    }
    if let Some(size) = &input.vm_preset {
        let (option, value) = machine(&options, size)?;
        now = Some(choose(&mut acp, &id, option, value, until).await?);
    }
    if let Some(now) = &now {
        all_taken(now, &names)?;
    }
    let needed = if limit.is_some() {
        LIMITED_START_TIME
    } else {
        START_TIME
    };
    if call.left() < needed {
        return Err(DriverError::Refused(
            "Devin answered too slowly, so nothing was started. Try again.".into(),
        ));
    }
    call.started(&id).await;
    call.may_send()?;
    let work = Work {
        line,
        reconnected: false,
        acp,
        id,
        text: message(input, repos),
        limit,
        until: until - MARGIN,
        record: call.record.clone(),
    };
    // Goes on when the request ends, so a session never runs without the limit a person set.
    let work = tokio::spawn(work.run());
    (work.await).unwrap_or_else(|_| Err(DriverError::Unconfirmed("The start was cut off.".into())))
}

/// What happens from the first message on. Holds the session's turn until the limit is settled.
struct Work {
    line: Box<dyn Line>,
    reconnected: bool,
    acp: Acp,
    id: String,
    text: String,
    limit: Option<u32>,
    until: Instant,
    record: Option<SessionRecord>,
}

impl Work {
    fn halted(&self) -> bool {
        self.record.as_ref().is_some_and(SessionRecord::halted)
    }

    async fn run(mut self) -> Result<SessionUpdate, DriverError> {
        let fate = say(&mut self.acp, &self.id, &self.text, None, self.until).await;
        let mut update = SessionUpdate {
            session_id: Some(self.id.clone()),
            ..SessionUpdate::default()
        };
        let taken = match fate {
            Fate::Refused(message) => return Err(DriverError::Refused(message)),
            Fate::Taken(now) => {
                if let Some(now) = now {
                    update = now.update();
                }
                true
            }
            Fate::Open(said) => {
                update.message = said;
                update.is_note = true;
                false
            }
        };
        if let Some(dollars) = self.limit {
            self.settle_limit(dollars, &mut update).await;
            // Also for a request that is over, or that ends as unknown.
            if let Some(record) = &self.record {
                record.settle(update.clone()).await;
            }
        }
        if taken {
            Ok(update)
        } else {
            Err(DriverError::Unconfirmed((update.message).unwrap_or_else(
                || "Devin has not confirmed the start.".into(),
            )))
        }
    }

    /// Connects once more. The program can end while the session goes on.
    async fn reconnect(&mut self, until: Instant) -> bool {
        if self.reconnected {
            return false;
        }
        self.reconnected = true;
        match self.line.open(until).await {
            Ok(acp) => {
                self.acp = acp;
                true
            }
            Err(_) => false,
        }
    }

    /// Sets the limit, or ends the session when that fails.
    async fn settle_limit(&mut self, dollars: u32, update: &mut SessionUpdate) {
        let until = Instant::now() + LIMIT_TIME;
        while !self.halted() {
            let by = until.min(Instant::now() + LIMIT_TRY);
            match set_limit(&mut self.acp, &self.id, dollars, by).await {
                Ok(()) => {
                    update.max_cost_cents = Some(dollars * 100);
                    return;
                }
                // Devin takes a limit a moment after the session exists.
                Err(Failure::Said { .. }) if Instant::now() + PAUSE < until => {
                    tokio::time::sleep(PAUSE).await;
                }
                Err(Failure::Lost) if self.reconnect(until).await => {}
                Err(_) => break,
            }
        }
        let halted = self.halted();
        let until = Instant::now() + STOP_TIME;
        if self.acp.broken() {
            self.reconnect(until).await;
        }
        let ended = stop(&mut self.acp, &self.id, false, until).await;
        let text = match (&ended, halted) {
            (Some(_), true) => "The session was stopped.",
            (Some(_), false) => "Devin did not take the cost limit, so the session was stopped.",
            (None, _) => {
                "Devin did not take the cost limit, and the session may be running without one. Stop it here or on Devin's page."
            }
        };
        update.lifecycle = Some(ended.map_or(Lifecycle::Unconfirmed, |now| now.lifecycle()));
        update.message = Some(text.into());
        update.is_note = true;
    }
}
