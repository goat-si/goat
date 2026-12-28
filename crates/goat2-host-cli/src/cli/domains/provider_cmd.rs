//! goat2 provider commands about accounts, on this machine or on another one of the fleet.
//!
//! Each account edit goes out as one patch_provider_accounts frame, which the machine that owns the accounts applies to
//! its present settings.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use goat2_contracts::account_settings::{MAX_TAKEN_ACCOUNT_IDS, next_account_id};
use goat2_contracts::{
    ClientFrame, HostFrame, HostSettings, MachineRef, ProviderAccountEdit, ProviderAuthPhase,
    ProviderAuthState, ProviderConfigPatch, ProviderInstanceId, RunningSessionSwitchPolicy,
    ServerProviderEntry,
};
use serde_json::{Value, json};

use super::console::Console;
use super::sign_in::{self, NeedsPersonHandoff, SignInResult};
use crate::cli::CliOutcome;
use crate::cli::args::{PolicyChange, ProviderCommand, SignInHandoff};
use crate::cli::client::{
    COMMAND_TIMEOUT, HostClient, accounts_named, alias_of, default_account, describe_account,
    policy_frame, resolve_account, resolve_account_of, resolve_driver, resolve_host_target,
    scrub_text,
};
use crate::cli::output::provider::{account_ref, account_rows, policy_values};

/// Providers whose accounts each keep their own sign-in, so a second account can be another person's or plan's. The
/// same list as SEPARATE_ACCOUNT_DRIVERS in apps/web/src/providers/view.ts, which says where each keeps it.
const SEPARATE_ACCOUNT_DRIVERS: [&str; 4] = ["codex", "claudeAgent", "antigravity", "grok"];
const ACP_REGISTRY: &str = "acpRegistry";

/// Machines provider list --all-hosts asks at once. Each takes two of the 16 remote feeds one connection may hold.
const MACHINES_AT_ONCE: usize = 8;
/// How long one of them may take.
const MACHINE_TIMEOUT: Duration = if cfg!(test) {
    Duration::from_secs(1)
} else {
    Duration::from_secs(10)
};
/// A sign-out stops the sessions of the account first.
const SIGN_OUT_TIMEOUT: Duration = Duration::from_secs(90);

type Answer = Result<Value, CliOutcome>;

/// What a command needs a host to know.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Needs {
    /// Frames every host knows. Another machine needs a host that relays them.
    Relay,
    /// As Relay, for the steps of a sign-in.
    SignIn,
    /// The account settings, here also.
    AccountSettings,
}

/// Runs one account command against the running host of data_dir.
pub async fn execute(data_dir: &Path, command: &ProviderCommand, json: bool) -> CliOutcome {
    execute_with_console(data_dir, command, &|| Console::open(json)).await
}

pub(super) async fn execute_with_console(
    data_dir: &Path,
    command: &ProviderCommand,
    make_console: &dyn Fn() -> Console,
) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(client) => client,
        Err(err) => return err,
    };
    let answer = run(&mut client, command, make_console).await;
    let secrets = client.secrets().to_vec();
    client.send_close().await;
    match answer {
        Ok(CliOutcome::Applied(mut value)) => {
            crate::control::redact_value(&mut value, &secrets);
            CliOutcome::Applied(value)
        }
        Ok(CliOutcome::NeedsPerson(mut value)) => {
            crate::control::redact_value(&mut value, &secrets);
            CliOutcome::NeedsPerson(value)
        }
        Ok(other) | Err(other) => other,
    }
}

async fn run(
    client: &mut HostClient,
    command: &ProviderCommand,
    make_console: &dyn Fn() -> Console,
) -> Result<CliOutcome, CliOutcome> {
    let (host, needs) = match command {
        ProviderCommand::Help { topic } => {
            let help = crate::cli::args::provider_help(topic.as_deref());
            return Ok(CliOutcome::Applied(json!({ "help": help })));
        }
        ProviderCommand::List {
            all_hosts: true, ..
        } => return list_all(client).await.map(CliOutcome::Applied),
        ProviderCommand::List { host, .. }
        | ProviderCommand::Logout { host, .. }
        | ProviderCommand::Remove { host, .. }
        | ProviderCommand::Add {
            host, login: false, ..
        } => (host, Needs::Relay),
        ProviderCommand::Add { host, .. } | ProviderCommand::Login { host, .. } => {
            (host, Needs::SignIn)
        }
        ProviderCommand::Use { host, .. }
        | ProviderCommand::Pause { host, .. }
        | ProviderCommand::Rename { host, .. }
        | ProviderCommand::Order { host, .. }
        | ProviderCommand::Policy { host, .. } => (host, Needs::AccountSettings),
    };
    let machine = resolve_host_target(client, host.as_deref()).await?;
    require(client, machine.as_ref(), needs).await?;
    let on = On {
        machine: machine.as_ref(),
        make_console,
    };
    let mut outcome = match command {
        ProviderCommand::Help { .. } | ProviderCommand::List { .. } => {
            CliOutcome::Applied(on.list(client).await?)
        }
        ProviderCommand::Add {
            driver,
            alias,
            login,
            ..
        } => on.add(client, driver, alias.as_deref(), *login).await?,
        ProviderCommand::Login {
            account,
            resume,
            handoff,
            ..
        } => {
            on.login(client, account.as_deref(), resume.as_deref(), *handoff)
                .await?
        }
        ProviderCommand::Logout { account, .. } => {
            CliOutcome::Applied(on.logout(client, account).await?)
        }
        ProviderCommand::Use {
            driver,
            account,
            move_threads,
            ..
        } => CliOutcome::Applied(
            on.use_account(client, driver, account, *move_threads)
                .await?,
        ),
        ProviderCommand::Pause {
            account, paused, ..
        } => CliOutcome::Applied(on.pause(client, account, *paused).await?),
        ProviderCommand::Rename { account, name, .. } => {
            CliOutcome::Applied(on.rename(client, account, name).await?)
        }
        ProviderCommand::Order {
            driver, accounts, ..
        } => CliOutcome::Applied(on.order(client, driver, accounts).await?),
        ProviderCommand::Remove { account, yes, .. } => {
            CliOutcome::Applied(on.remove(client, account, *yes).await?)
        }
        ProviderCommand::Policy { change, .. } => {
            CliOutcome::Applied(on.policy(client, change).await?)
        }
    };
    if let Some(machine) = &machine {
        match &mut outcome {
            CliOutcome::Applied(value) | CliOutcome::NeedsPerson(value) => {
                value["machine"] = json!(machine);
            }
            _ => {}
        }
    }
    Ok(outcome)
}

/// Refuses before anything is sent: an older host does not know the frames, or runs one that names another machine
/// as its own.
async fn require(
    client: &mut HostClient,
    machine: Option<&MachineRef>,
    needs: Needs,
) -> Result<(), CliOutcome> {
    if machine.is_none() && needs != Needs::AccountSettings {
        return Ok(());
    }
    let support = client.host_support().await?;
    let outdated = |what: &str| {
        Err(CliOutcome::error(
            "host_outdated",
            format!(
                "GOAT on this machine is an older version that cannot {what}. Update GOAT here, then try again."
            ),
        ))
    };
    if machine.is_some() && !support.remote_settings {
        return outdated("manage providers on another machine");
    }
    if machine.is_some() && needs == Needs::SignIn && !support.remote_provider_flows {
        return outdated("sign in to providers on another machine");
    }
    if needs == Needs::AccountSettings && !support.account_settings {
        return outdated("change account settings");
    }
    Ok(())
}

/// The machine a command acts on.
struct On<'a> {
    machine: Option<&'a MachineRef>,
    make_console: &'a dyn Fn() -> Console,
}

impl On<'_> {
    fn needs_person_payload(
        &self,
        account: &ServerProviderEntry,
        handoff: &NeedsPersonHandoff,
    ) -> Value {
        let there = self
            .machine
            .map(|m| format!(" --host {}", m.node_id))
            .unwrap_or_default();
        let resume_command = handoff
            .flow_id
            .as_deref()
            .filter(|id| !id.is_empty() && !id.chars().any(|c| c.is_control() || c.is_whitespace()))
            .map(|flow_id| {
                format!(
                    "goat2 provider login {} --resume {flow_id}{there}",
                    account.instance_id
                )
            });
        let instructions = match (&handoff.flow_id, &resume_command) {
            (Some(flow_id), Some(cmd)) => format!(
                "This sign-in needs a person at a terminal {}. The sign-in flow ({flow_id}) was left active. Complete it in Settings > Providers in GOAT, or run `{cmd}` in your own terminal.",
                handoff.reason
            ),
            _ => format!(
                "This sign-in needs a person at a terminal {}. The sign-in flow was left active. Complete it in Settings > Providers in GOAT, or run `goat2 provider login {}{there}` in your own terminal.",
                handoff.reason, account.instance_id
            ),
        };
        let mut payload = json!({
            "signedIn": false,
            "needs_person": true,
            "flowId": handoff.flow_id,
            "origin": handoff.origin,
            "account": account_ref(account),
            "instructions": instructions,
            "message": instructions,
        });
        if let Some(cmd) = resume_command {
            payload["resumeCommand"] = json!(cmd);
        }
        payload
    }

    async fn list(&self, client: &mut HostClient) -> Answer {
        let providers = client.providers_of(self.machine).await?;
        let settings = client.settings_of(self.machine).await?;
        Ok(json!({ "providers": account_rows(&providers, &settings) }))
    }

    async fn add(
        &self,
        client: &mut HostClient,
        driver: &str,
        alias: Option<&str>,
        login: bool,
    ) -> Result<CliOutcome, CliOutcome> {
        let providers = client.providers_of(self.machine).await?;
        let driver = resolve_driver(&providers, driver)?;
        if driver == ACP_REGISTRY {
            return Err(CliOutcome::error(
                "unsupported_driver",
                "Add a registry agent from Settings > Providers in GOAT: it needs the agent to install.",
            ));
        }
        if !SEPARATE_ACCOUNT_DRIVERS.contains(&driver.as_str()) {
            return Err(CliOutcome::error(
                "unsupported_driver",
                format!(
                    "{driver} keeps one sign-in for the whole machine, so a second account would be the same one."
                ),
            ));
        }
        if let Some(alias) = alias {
            refuse_used_alias(&providers, &driver, alias, None)?;
        }
        let settings = client.settings_of(self.machine).await?;
        // Another window can take the id first: the host then refuses it, and the next free one is asked for.
        let mut refused: Vec<String> = Vec::new();
        let id = loop {
            let id =
                ProviderInstanceId::from(free_account_id(&providers, &settings, &driver, &refused));
            let req_id = client.next_id("provider-add");
            let frame = ClientFrame::SetProviderInstance {
                req_id: req_id.clone(),
                client_request_id: client.next_id("req"),
                instance_id: id.clone(),
                driver: driver.clone(),
                acp_agent_id: None,
                enabled: true,
                display_name: alias.map(str::to_owned),
                config: ProviderConfigPatch::default(),
                environment: Vec::new(),
                create_only: true,
                machine: self.machine.cloned(),
            };
            match client.send_command(&req_id, &frame, COMMAND_TIMEOUT).await {
                Ok(_) => break id,
                Err(CliOutcome::Error { code, .. })
                    if code == "instance_exists" && refused.len() < MAX_TAKEN_ACCOUNT_IDS =>
                {
                    refused.push(id.to_string());
                }
                Err(why) => return Err(why),
            }
        };
        let mut answer = json!({
            "added": true,
            "account": {"instanceId": id, "driver": driver, "alias": alias},
        });
        if login {
            let providers = client.providers_of(self.machine).await?;
            let account = resolve_account(&providers, id.as_str())?;
            let signed_in = self.sign_in(client, account, None, None).await;
            match signed_in {
                Ok(SignInResult::SignedIn) => {
                    answer["signedIn"] = true.into();
                    // The sign-in said who it is. It worked, so a list that cannot be read now only leaves the name out.
                    if let Ok(providers) = client.providers_of(self.machine).await
                        && let Some(account) = providers.iter().find(|p| p.instance_id == id)
                    {
                        answer["account"] = account_ref(account);
                    }
                }
                Ok(SignInResult::NeedsPerson(handoff)) => {
                    let mut payload = self.needs_person_payload(account, &handoff);
                    payload["added"] = true.into();
                    return Ok(CliOutcome::NeedsPerson(payload));
                }
                Err(why) => {
                    let there = self
                        .machine
                        .map(|m| format!(" --host {}", m.node_id))
                        .unwrap_or_default();
                    let added =
                        alias.map_or_else(|| id.to_string(), |alias| format!("{alias} ({id})"));
                    return Err(with_note(
                        why,
                        &format!(
                            "{added} was added and is not signed in. Try again with goat2 provider login {id}{there}, or remove it with goat2 provider remove {id}{there}."
                        ),
                    ));
                }
            }
        }
        Ok(CliOutcome::Applied(answer))
    }

    async fn sign_in(
        &self,
        client: &mut HostClient,
        account: &ServerProviderEntry,
        handoff: Option<SignInHandoff>,
        resume_flow: Option<ProviderAuthState>,
    ) -> Result<SignInResult, CliOutcome> {
        let console = (self.make_console)();
        Box::pin(sign_in::run(
            client,
            self.machine,
            account,
            handoff,
            resume_flow,
            console,
        ))
        .await
    }

    async fn login(
        &self,
        client: &mut HostClient,
        wanted: Option<&str>,
        resume: Option<&str>,
        handoff: Option<SignInHandoff>,
    ) -> Result<CliOutcome, CliOutcome> {
        let providers = client.providers_of(self.machine).await?;
        let there = self
            .machine
            .map(|m| format!(" --host {}", m.node_id))
            .unwrap_or_default();
        let (account, resume_flow) = match resume {
            Some(flow_id) => {
                let account = match wanted {
                    Some(wanted) => {
                        let account = resolve_account(&providers, wanted)?;
                        let matches_flow = account
                            .auth_flow
                            .as_ref()
                            .is_some_and(|flow| flow.flow_id.as_deref() == Some(flow_id));
                        if !matches_flow {
                            return Err(CliOutcome::error(
                                "sign_in_flow_not_found",
                                format!(
                                    "no active sign-in flow '{flow_id}' for {}. Start a new sign-in with goat2 provider login {}{there}.",
                                    describe_account(account),
                                    account.instance_id
                                ),
                            ));
                        }
                        account
                    }
                    None => providers
                        .iter()
                        .find(|p| {
                            p.auth_flow
                                .as_ref()
                                .is_some_and(|flow| flow.flow_id.as_deref() == Some(flow_id))
                        })
                        .ok_or_else(|| {
                            CliOutcome::error(
                                "sign_in_flow_not_found",
                                format!(
                                    "no active sign-in flow '{flow_id}' found. Run goat2 provider list{there} to see accounts, or start a new sign-in with goat2 provider login <account>{there}."
                                ),
                            )
                        })?,
                };
                let flow = account.auth_flow.clone().ok_or_else(|| {
                    CliOutcome::error(
                        "sign_in_flow_not_found",
                        format!("no active sign-in flow '{flow_id}' found."),
                    )
                })?;
                (account, Some(flow))
            }
            None => {
                let wanted = wanted.ok_or_else(|| {
                    CliOutcome::error(
                        "invalid_arguments",
                        "usage: goat2 provider login [<account>] [--resume <flow_id>] [--handoff browser|aside] [--host <host>]",
                    )
                })?;
                (resolve_account(&providers, wanted)?, None)
            }
        };
        match self.sign_in(client, account, handoff, resume_flow).await? {
            SignInResult::SignedIn => {
                let mut answer = json!({ "signedIn": true, "account": account_ref(account) });
                if let Some(flow_id) = resume {
                    answer["resumed"] = true.into();
                    answer["flowId"] = json!(flow_id);
                }
                Ok(CliOutcome::Applied(answer))
            }
            SignInResult::NeedsPerson(handoff) => Ok(CliOutcome::NeedsPerson(
                self.needs_person_payload(account, &handoff),
            )),
        }
    }

    async fn logout(&self, client: &mut HostClient, wanted: &str) -> Answer {
        let providers = client.providers_of(self.machine).await?;
        let account = resolve_account(&providers, wanted)?;
        let before = client.settings_of(self.machine).await?;
        let req_id = client.next_id("provider-logout");
        let frame = ClientFrame::ProviderAuthLogout {
            req_id: req_id.clone(),
            client_request_id: client.next_id("req"),
            instance_id: account.instance_id.clone(),
            machine: self.machine.cloned(),
        };
        let value = client
            .send_command(&req_id, &frame, SIGN_OUT_TIMEOUT)
            .await?;
        // A provider can answer that its sign-out failed (Codex).
        if let Some(state) = value.and_then(|v| v.auth_state)
            && state.phase == ProviderAuthPhase::Failed
        {
            let why = state.message.unwrap_or_default();
            return Err(CliOutcome::error(
                "sign_out_failed",
                format!(
                    "{} is still signed in. {}",
                    describe_account(account),
                    scrub_text(&why, client.secrets())
                ),
            ));
        }
        // The host moves the default before it answers.
        let after = client.settings_of(self.machine).await?;
        let driver = account.driver.as_str();
        let (old, new) = (
            default_account(&providers, &before, driver),
            default_account(&providers, &after, driver),
        );
        Ok(json!({
            "signedOut": true,
            "account": account_ref(account),
            "defaultMoved": old.map(|a| &a.instance_id) != new.map(|a| &a.instance_id),
            "defaultAccount": new.map(account_ref),
        }))
    }

    async fn use_account(
        &self,
        client: &mut HostClient,
        driver: &str,
        wanted: &str,
        move_threads: bool,
    ) -> Answer {
        let providers = client.providers_of(self.machine).await?;
        let driver = resolve_driver(&providers, driver)?;
        let account = resolve_account_of(&providers, &driver, wanted)?;
        let edit = ProviderAccountEdit::SetDefault {
            instance_id: account.instance_id.clone(),
            expected: None,
        };
        let mut accounts = client.edit_accounts(self.machine, &driver, edit).await?;
        let mut moving = move_threads;
        if move_threads {
            let edit = ProviderAccountEdit::MoveThreads {
                instance_id: account.instance_id.clone(),
                thread_ids: None,
            };
            accounts = client.edit_accounts(self.machine, &driver, edit).await?;
        } else if accounts.affected_threads.is_some() {
            let settings = client.settings_of(self.machine).await?;
            moving = settings.effective_running_session_switch_policy()
                == RunningSessionSwitchPolicy::Restart;
        }
        let mut answer = json!({ "driver": driver, "defaultAccount": account_ref(account) });
        if let Some(count) = accounts.affected_threads {
            answer["threads"] = json!({ "count": count, "moving": moving });
        }
        Ok(answer)
    }

    async fn pause(&self, client: &mut HostClient, wanted: &str, paused: bool) -> Answer {
        let providers = client.providers_of(self.machine).await?;
        let account = resolve_account(&providers, wanted)?;
        let edit = ProviderAccountEdit::SetPaused {
            instance_id: account.instance_id.clone(),
            paused,
        };
        client
            .edit_accounts(self.machine, &account.driver, edit)
            .await?;
        Ok(json!({ "account": account_ref(account), "paused": paused }))
    }

    async fn rename(&self, client: &mut HostClient, wanted: &str, name: &str) -> Answer {
        let providers = client.providers_of(self.machine).await?;
        let account = resolve_account(&providers, wanted)?;
        refuse_used_alias(&providers, &account.driver, name, Some(account))?;
        let edit = ProviderAccountEdit::SetDisplayName {
            instance_id: account.instance_id.clone(),
            display_name: name.to_owned(),
        };
        let accounts = client
            .edit_accounts(self.machine, &account.driver, edit)
            .await?;
        let mut renamed = account_ref(account);
        renamed["alias"] = json!(accounts.display_name);
        Ok(json!({ "account": renamed, "previousAlias": alias_of(account) }))
    }

    async fn order(&self, client: &mut HostClient, driver: &str, wanted: &[String]) -> Answer {
        let providers = client.providers_of(self.machine).await?;
        let driver = resolve_driver(&providers, driver)?;
        let instance_ids = wanted
            .iter()
            .map(|one| resolve_account_of(&providers, &driver, one).map(|a| a.instance_id.clone()))
            .collect::<Result<Vec<_>, _>>()?;
        let edit = ProviderAccountEdit::SetOrder { instance_ids };
        let accounts = client.edit_accounts(self.machine, &driver, edit).await?;
        Ok(json!({ "driver": driver, "order": accounts.order }))
    }

    async fn remove(&self, client: &mut HostClient, wanted: &str, yes: bool) -> Answer {
        let providers = client.providers_of(self.machine).await?;
        let account = resolve_account(&providers, wanted)?;
        let name = describe_account(account);
        // The host's own rule, said before the question.
        if account.driver != ACP_REGISTRY && account.instance_id.as_str() == account.driver {
            return Err(CliOutcome::error(
                "not_removable",
                format!(
                    "{name} is the first account of {} and stays. Turn it off with goat2 provider disable {}, or sign it out with goat2 provider logout.",
                    account.driver, account.instance_id
                ),
            ));
        }
        if !yes {
            let place = self
                .machine
                .map(|m| format!(" from {}", m.name))
                .unwrap_or_default();
            let mut console = (self.make_console)();
            if !console.can_type() {
                return Err(CliOutcome::error(
                    "confirmation_required",
                    format!(
                        "nobody can be asked here. Add --yes to remove {name}{place} with its saved sign-in and settings"
                    ),
                ));
            }
            let question = format!("Remove {name}{place} with its saved sign-in and settings?");
            if !console.confirm(&question).await? {
                return Err(CliOutcome::error(
                    "not_confirmed",
                    format!("{name} was kept."),
                ));
            }
        }
        let settings = client.settings_of(self.machine).await?;
        let was_default = default_account(&providers, &settings, &account.driver)
            .is_some_and(|default| default.instance_id == account.instance_id);
        let req_id = client.next_id("provider-remove");
        let frame = ClientFrame::DeleteProviderInstance {
            req_id: req_id.clone(),
            client_request_id: client.next_id("req"),
            instance_id: account.instance_id.clone(),
            machine: self.machine.cloned(),
        };
        client
            .send_command(&req_id, &frame, COMMAND_TIMEOUT)
            .await?;
        Ok(json!({
            "removed": true, "account": account_ref(account), "wasDefault": was_default,
        }))
    }

    async fn policy(&self, client: &mut HostClient, change: &PolicyChange) -> Answer {
        if *change == PolicyChange::default() {
            let settings = client.settings_of(self.machine).await?;
            return Ok(json!({ "policy": policy_values(&settings) }));
        }
        let req_id = client.next_id("provider-policy");
        let key = client.next_id("req");
        let frame = policy_frame(req_id.clone(), key, change, self.machine.cloned());
        client
            .send_command(&req_id, &frame, COMMAND_TIMEOUT)
            .await?;
        let settings = client.settings_of(self.machine).await?;
        if !keeps(&settings, change) {
            // A machine from before these settings answers ok and drops them.
            return Err(match self.machine {
                Some(machine) => CliOutcome::error(
                    "remote_outdated",
                    format!(
                        "{} did not keep the change. It runs an older GOAT 2, update it to set account policies there.",
                        machine.name
                    ),
                ),
                None => CliOutcome::error(
                    "policy_not_kept",
                    "the host answered, but the policy reads differently now. Something else may have changed it: run goat2 provider policy to see it",
                ),
            });
        }
        Ok(json!({ "policy": policy_values(&settings) }))
    }
}

fn keeps(settings: &HostSettings, change: &PolicyChange) -> bool {
    let is = |wanted: Option<bool>, now: bool| wanted.is_none_or(|wanted| wanted == now);
    is(change.auto_switch, settings.automatic_account_switching)
        && is(
            change.exclude_api_keys,
            settings.exclude_api_keys_from_auto_switch,
        )
        && is(change.codex_credits, settings.codex_allow_extra_credits)
        && is(change.passive_only, !settings.claude_oauth_usage_checks)
        && (change.session_switch.is_none()
            || change.session_switch == settings.running_session_switch_policy)
}

/// driver:alias must name one account, so an alias another account of the driver has is refused.
fn refuse_used_alias(
    providers: &[ServerProviderEntry],
    driver: &str,
    alias: &str,
    except: Option<&ServerProviderEntry>,
) -> Result<(), CliOutcome> {
    let used = accounts_named(providers, driver, alias)
        .into_iter()
        .find(|a| except.is_none_or(|own| own.instance_id != a.instance_id));
    match used {
        Some(other) => Err(CliOutcome::error(
            "alias_in_use",
            format!(
                "{} is already called {alias}. Choose another name.",
                other.instance_id
            ),
        )),
        None => Ok(()),
    }
}

/// The next free id, as the app names them. An id the account settings still name (a removed account that was paused or
/// the default) is not used again, because the new account would take over those settings.
fn free_account_id(
    providers: &[ServerProviderEntry],
    settings: &HostSettings,
    driver: &str,
    refused: &[String],
) -> String {
    let named = settings
        .driver_default_accounts
        .get(driver)
        .into_iter()
        .chain(
            [&settings.paused_accounts, &settings.provider_account_order]
                .into_iter()
                .filter_map(|lists| lists.get(driver))
                .flatten(),
        )
        .map(String::as_str);
    let listed = providers.iter().map(|p| p.instance_id.as_str());
    let refused = refused.iter().map(String::as_str);
    next_account_id(driver, listed.chain(named).chain(refused))
}

fn with_note(error: CliOutcome, note: &str) -> CliOutcome {
    match error {
        CliOutcome::Error { code, message } => CliOutcome::Error {
            code,
            message: format!("{message} {note}"),
        },
        other => other,
    }
}

/// One machine of provider list --all-hosts while its answers come in.
#[derive(Default)]
struct Row {
    providers: Option<Vec<ServerProviderEntry>>,
    settings: Option<Box<HostSettings>>,
    failed: Option<(String, String)>,
}

impl Row {
    fn is_done(&self) -> bool {
        self.failed.is_some() || (self.providers.is_some() && self.settings.is_some())
    }
}

/// The accounts of every machine of the fleet. A machine that does not answer is a row with its reason.
async fn list_all(client: &mut HostClient) -> Answer {
    let machines: Vec<Option<MachineRef>> = match client.get_fleet().await {
        Ok(fleet) => fleet
            .machines
            .into_iter()
            .map(|m| Some(m.status.machine))
            .collect(),
        // No fleet on this host: this machine is all there is.
        Err(CliOutcome::Error { code, .. }) if code == "not_available" => vec![None],
        Err(err) => return Err(err),
    };
    let relays = machines.len() < 2 || client.host_support().await?.remote_settings;
    let mut hosts = Vec::with_capacity(machines.len());
    for (at, some) in machines.chunks(MACHINES_AT_ONCE).enumerate() {
        // The first row of a fleet snapshot is the machine that sent it.
        let is_here = |i: usize| at == 0 && i == 0;
        let mut rows: Vec<Row> = some.iter().map(|_| Row::default()).collect();
        for (i, row) in rows.iter_mut().enumerate() {
            if !is_here(i) && !relays {
                row.failed = Some((
                    "host_outdated".to_owned(),
                    "GOAT on this machine is an older version that cannot read another one. Update GOAT here."
                        .to_owned(),
                ));
            }
        }
        let targets: Vec<Option<&MachineRef>> = some
            .iter()
            .enumerate()
            .map(|(i, machine)| machine.as_ref().filter(|_| !is_here(i)))
            .collect();
        read_rows(client, &targets, &mut rows).await?;
        for (i, (machine, row)) in some.iter().zip(rows).enumerate() {
            let mut shown = match (row.failed, row.providers, row.settings) {
                (None, Some(providers), Some(settings)) => {
                    json!({"status": "ok", "providers": account_rows(&providers, &settings)})
                }
                (failed, ..) => {
                    let (reason, message) = failed.unwrap_or_else(|| {
                        (
                            "timeout".to_owned(),
                            "It did not answer in time.".to_owned(),
                        )
                    });
                    json!({"status": "error", "reason": reason, "message": message, "providers": []})
                }
            };
            shown["machine"] = json!(machine);
            shown["local"] = is_here(i).into();
            hosts.push(shown);
        }
    }
    Ok(json!({ "hosts": hosts }))
}

/// Asks every target that did not fail yet at once, and stops waiting for the last one after [MACHINE_TIMEOUT].
async fn read_rows(
    client: &mut HostClient,
    targets: &[Option<&MachineRef>],
    rows: &mut [Row],
) -> Result<(), CliOutcome> {
    let mut asked: BTreeMap<String, usize> = BTreeMap::new();
    for (i, machine) in targets.iter().enumerate() {
        if rows[i].is_done() {
            continue;
        }
        for providers in [true, false] {
            let sub_id = client.next_id("all-hosts");
            let machine = machine.cloned();
            let frame = if providers {
                ClientFrame::SubscribeProviders {
                    sub_id: sub_id.clone(),
                    machine,
                }
            } else {
                ClientFrame::SubscribeSettings {
                    sub_id: sub_id.clone(),
                    machine,
                }
            };
            client.send_frame(&frame).await?;
            asked.insert(sub_id, i);
        }
    }
    let deadline = tokio::time::Instant::now() + MACHINE_TIMEOUT;
    while !rows.iter().all(Row::is_done) {
        let frame = match client.next_host_frame_opt(Some(deadline)).await {
            Ok(frame) => frame,
            Err(CliOutcome::Error { code, .. }) if code == "timeout" => break,
            Err(err) => return Err(err),
        };
        match frame {
            HostFrame::Providers {
                sub_id, providers, ..
            } => {
                if let Some(i) = asked.get(&sub_id) {
                    rows[*i].providers = Some(providers);
                }
            }
            HostFrame::Settings {
                sub_id, settings, ..
            } => {
                if let Some(i) = asked.get(&sub_id) {
                    rows[*i].settings = Some(Box::new(settings));
                }
            }
            HostFrame::Error {
                sub_id: Some(sub_id),
                code,
                message,
                ..
            } => {
                if let Some(i) = asked.get(&sub_id) {
                    rows[*i].failed = Some((code, scrub_text(&message, client.secrets())));
                }
            }
            _ => {}
        }
    }
    for sub_id in asked.into_keys() {
        client
            .send_frame(&ClientFrame::Unsubscribe { sub_id })
            .await?;
    }
    Ok(())
}
