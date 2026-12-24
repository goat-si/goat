//! Arguments of `goat2 cloud`. They become a `cloud_agent` request, and the contract checks its values.

use std::path::PathBuf;

use goat2_contracts::CloudAgentRequest;
use serde_json::{Map, Value, json};

use super::{CliCommand, ParseError, flag_name_only};

const CLOUD_USAGE: &str = "usage: goat2 cloud <capabilities|preflight|start|list|status|sleep|wake|keep-awake|raise-budget|stop> (see goat2 --help)";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudCommand {
    pub request: CloudAgentRequest,
    /// Repeats an earlier write instead of sending a new one.
    pub request_id: Option<String>,
    /// Holds the prompt of a start. Read when the command runs.
    pub prompt_file: Option<PathBuf>,
}

/// The options that were given. Every command takes out the ones it knows, and what is left is refused.
struct Given {
    id: Option<String>,
    values: Vec<(String, String)>,
    switches: Vec<String>,
    json: bool,
}

const VALUES: [&str; 14] = [
    "--provider",
    "--account",
    "--repo",
    "--branch",
    "--prompt",
    "--prompt-file",
    "--title",
    "--model",
    "--effort",
    "--vm",
    "--os",
    "--max-cost-cents",
    "--limit",
    "--cursor",
];
const SWITCHES: [&str; 4] = ["--refresh", "--alternatives", "--allow-wake", "--off"];

impl Given {
    fn read(tail: &[String], json: bool) -> Result<Self, ParseError> {
        let mut given = Self {
            id: None,
            values: Vec::new(),
            switches: Vec::new(),
            json,
        };
        let mut rest = tail.iter();
        while let Some(arg) = rest.next() {
            let (flag, inline) = match arg.split_once('=') {
                Some((flag, value)) if flag.starts_with("--") => (flag, Some(value.to_owned())),
                _ => (arg.as_str(), None),
            };
            if VALUES.contains(&flag) || flag == "--request-id" {
                let value = inline.or_else(|| rest.next().cloned());
                let Some(value) = value else {
                    return Err(given.wrong(format!("{flag} needs a value")));
                };
                given.values.push((flag.to_owned(), value));
            } else if SWITCHES.contains(&flag) && inline.is_none() {
                given.switches.push(flag.to_owned());
            } else if !flag.starts_with("--") && given.id.is_none() {
                given.id = Some(arg.clone());
            } else {
                let name = flag_name_only(arg);
                return Err(given.wrong(format!("unknown option '{name}' ({CLOUD_USAGE})")));
            }
        }
        Ok(given)
    }

    fn wrong(&self, message: impl Into<String>) -> ParseError {
        ParseError::new("invalid_arguments", message, self.json)
    }

    fn take(&mut self, flag: &str) -> Result<Option<String>, ParseError> {
        let found = self.values.iter().position(|(name, _)| name == flag);
        let value = found.map(|at| self.values.remove(at).1);
        if self.values.iter().any(|(name, _)| name == flag) {
            return Err(self.wrong(format!("{flag} was given twice")));
        }
        Ok(value)
    }

    fn needs(&mut self, flag: &str) -> Result<String, ParseError> {
        let value = self.take(flag)?;
        value.ok_or_else(|| self.wrong(format!("{flag} is missing")))
    }

    fn number(&mut self, flag: &str) -> Result<Option<u32>, ParseError> {
        let Some(value) = self.take(flag)? else {
            return Ok(None);
        };
        let number = value.parse::<u32>().ok().filter(|number| *number > 0);
        number
            .map(Some)
            .ok_or_else(|| self.wrong(format!("{flag} must be a whole number above 0")))
    }

    fn switch(&mut self, flag: &str) -> bool {
        let before = self.switches.len();
        self.switches.retain(|name| name != flag);
        self.switches.len() < before
    }

    fn session(&mut self) -> Result<String, ParseError> {
        let id = self.id.take();
        id.ok_or_else(|| self.wrong("the session id is missing"))
    }

    fn allows_wake(&mut self) -> Result<(), ParseError> {
        if self.switch("--allow-wake") {
            return Ok(());
        }
        let message =
            "this can start the session's machine and cost money, so it needs --allow-wake";
        Err(ParseError::new("would_wake", message, self.json))
    }

    /// The provider, the account and the repositories. `--branch` belongs to the `--repo` before it.
    fn target(&mut self) -> Result<Map<String, Value>, ParseError> {
        let provider = self.needs("--provider")?;
        let provider = if provider.ends_with("Cloud") {
            provider
        } else {
            format!("{provider}Cloud")
        };
        let mut input = Map::from_iter([("providerId".to_owned(), json!(provider))]);
        if let Some(account) = self.take("--account")? {
            input.insert("providerInstanceId".to_owned(), json!(account));
        }
        let mut repos: Vec<Value> = Vec::new();
        for (flag, value) in std::mem::take(&mut self.values) {
            match (flag.as_str(), repos.last_mut()) {
                ("--repo", _) => repos.push(json!({ "remoteUrl": value })),
                ("--branch", Some(repo)) if repo.get("branch").is_none() => {
                    repo["branch"] = json!(value);
                }
                ("--branch", _) => return Err(self.wrong("--branch belongs after its --repo")),
                _ => self.values.push((flag, value)),
            }
        }
        input.insert("repos".to_owned(), json!(repos));
        Ok(input)
    }
}

pub(super) fn parse_cloud(rest: &[String], json: bool) -> Result<CliCommand, ParseError> {
    let Some((step, tail)) = rest.split_first() else {
        return Err(ParseError::new("invalid_arguments", CLOUD_USAGE, json));
    };
    let mut given = Given::read(tail, json)?;
    let request_id = given.take("--request-id")?;
    let mut prompt_file = None;
    let request = match step.as_str() {
        "capabilities" => json!({ "kind": "overview" }),
        "preflight" => {
            let mut input = given.target()?;
            input.insert("refresh".to_owned(), json!(given.switch("--refresh")));
            let all = given.switch("--alternatives");
            input.insert("includeAlternatives".to_owned(), json!(all));
            json!({ "kind": "preflight", "input": input })
        }
        "start" => {
            let mut input = given.target()?;
            prompt_file = given.take("--prompt-file")?.map(PathBuf::from);
            let prompt = match (given.take("--prompt")?, &prompt_file) {
                (Some(prompt), None) => prompt,
                // Replaced by the file's text when the command runs.
                (None, Some(_)) => "-".to_owned(),
                _ => return Err(given.wrong("pass either --prompt or --prompt-file")),
            };
            input.insert("prompt".to_owned(), json!(prompt));
            for (flag, field) in [
                ("--title", "title"),
                ("--model", "model"),
                ("--effort", "effort"),
                ("--vm", "vmPreset"),
                ("--os", "operatingSystem"),
            ] {
                if let Some(value) = given.take(flag)? {
                    input.insert(field.to_owned(), json!(value));
                }
            }
            if let Some(cents) = given.number("--max-cost-cents")? {
                input.insert("maxCostCents".to_owned(), json!(cents));
            }
            json!({ "kind": "spawn", "input": input })
        }
        "status" if given.id.is_some() => {
            let refresh = given.switch("--refresh");
            json!({ "kind": "session", "id": given.session()?, "refresh": refresh })
        }
        "list" | "status" => {
            let mut page = Map::from_iter([("kind".to_owned(), json!("sessions"))]);
            if let Some(limit) = given.number("--limit")? {
                page.insert("limit".to_owned(), json!(limit));
            }
            if let Some(cursor) = given.take("--cursor")? {
                page.insert("cursor".to_owned(), json!(cursor));
            }
            Value::Object(page)
        }
        "sleep" => control(&mut given, json!({ "kind": "sleep" }))?,
        "stop" => control(&mut given, json!({ "kind": "stop" }))?,
        "keep-awake" => {
            let off = given.switch("--off");
            let kind = if off { "cancelKeepAwake" } else { "keepAwake" };
            control(&mut given, json!({ "kind": kind }))?
        }
        "wake" => {
            given.allows_wake()?;
            control(&mut given, json!({ "kind": "wake" }))?
        }
        "raise-budget" => {
            given.allows_wake()?;
            let Some(cents) = given.number("--max-cost-cents")? else {
                return Err(given.wrong("--max-cost-cents is missing"));
            };
            control(
                &mut given,
                json!({ "kind": "raiseBudgetAndResume", "maxCostCents": cents }),
            )?
        }
        _ => return Err(given.wrong(CLOUD_USAGE)),
    };
    let left = (given.values.iter().map(|(name, _)| name)).chain(&given.switches);
    if let Some(name) = left.chain(&given.id).next() {
        return Err(given.wrong(format!("goat2 cloud {step} does not take '{name}'")));
    }
    let request: CloudAgentRequest = serde_json::from_value(request)
        .map_err(|error| given.wrong(format!("a value is not valid: {error}")))?;
    if request_id.is_some() && !request.is_write() {
        return Err(given.wrong("--request-id repeats a step that changes something"));
    }
    if request_id
        .as_ref()
        .is_some_and(|id| id.trim().is_empty() || id.len() > 256)
    {
        return Err(given.wrong("--request-id must have 1 to 256 characters"));
    }
    Ok(CliCommand::Cloud(CloudCommand {
        request,
        request_id,
        prompt_file,
    }))
}

fn control(given: &mut Given, control: Value) -> Result<Value, ParseError> {
    Ok(json!({ "kind": "control", "id": given.session()?, "control": control }))
}
