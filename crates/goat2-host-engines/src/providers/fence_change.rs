//! Who may change what a provider account runs and reads while the Vault fence is on.
//!
//! GOAT starts some programs of the accounts without the fence. An agent behind it could ask GOAT to use another program, or
//! another home with commands in it. So a change of such a setting counts only when it carries the mark of the person's own
//! device ([is_from_own_device]). Everybody else is refused, and that includes callers that nobody thought of yet: every
//! function that saves `provider-instances.json` asks [Before::admit] first.
//!
//! What a person changed is handed to the fence as soon as it is saved ([Change::take_over]).
//!
//! No value of a setting is part of an answer.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use goat2_engine_api::vault_fence::{
    AccountChange, Choice, Chosen, HostFence, ProgramRefusal, installed, is_from_own_device,
};

use super::fence_choices::by_account;
use super::saved::Secrets;
use super::{
    ACP_REGISTRY, ProviderInstance, ProviderRefusal, Providers, secret_config_storage_key, settings,
};

/// Settings that everybody may change: how the account works with models, and its sign-in, which linked machines may
/// change too. A setting that is not here counts as one that changes what the account runs or reads.
const OPEN_TO_ALL: &[&str] = &[
    settings::API_KEY,
    settings::ASIDE_ACCOUNT,
    settings::ASIDE_API_TOKEN,
    settings::ASIDE_HOST,
    settings::ASIDE_PROFILE,
    settings::AUTH_METHOD,
    settings::AUTH_METHOD_ID,
    settings::AUTO_COMPACT_WINDOW,
    settings::CODE_MODE,
    settings::GCP_LOCATION,
    settings::GCP_PROJECT,
    settings::GROK_LEGACY_SUB,
    settings::READ_MINIMAX_CODE_QUOTA,
    settings::REFUSAL_FALLBACK_MODELS,
    settings::SERVER_PASSWORD,
    settings::USE_SYSTEM_LOGIN,
];

const WHERE: &str = "Change it in GOAT's own window on the computer that has the account";
const NOT_FROM_HERE: &str = "While the Vault fence is on, only the person can change which program, home folder, arguments, environment variables or server address a provider account uses.";
const REMOVES_FOR_OTHERS: &str = "While the Vault fence is on, only the person can remove this account, because another account shares its home folder.";
const SIGN_IN_LEADS_ELSEWHERE: &str = "While the Vault fence is on, a sign-in cannot set an environment variable that decides which files or programs this account uses. Set it in the account's settings in GOAT's own window on this computer.";
const HOOKS: &str = "While the Vault fence is on, only the person can decide which Codex hooks run. Do it in GOAT's own window on the computer that has the account.";

/// The accounts before a change, while a fence is installed. No Debug: it holds secrets.
pub(super) struct Before {
    fence: Arc<dyn HostFence>,
    instances: Vec<ProviderInstance>,
    secrets: Secrets,
}

/// A change that may be saved.
pub(super) struct Change {
    fence: Arc<dyn HostFence>,
    change: AccountChange,
}

impl Providers {
    /// Call it with the writer mutex held. None without a fence, and then nothing is different.
    pub(super) fn before_change(&self) -> Option<Before> {
        let fence = installed()?;
        let state = self.locked();
        Some(Before {
            fence,
            instances: state.instances.clone(),
            secrets: state.secrets.clone(),
        })
    }

    /// Refuse the values of a sign-in that would lead the account to other files. The names can come from the provider's
    /// program, and whoever signs in chooses the values. Call it with the writer mutex held.
    pub(super) fn check_sign_in_values(
        &self,
        instances: &[ProviderInstance],
        secrets: &Secrets,
    ) -> Result<(), String> {
        let Some(before) = self.before_change() else {
            return Ok(());
        };
        let then = by_account(&self.data_dir, &before.instances, before.secrets);
        if then == by_account(&self.data_dir, instances, secrets.clone()) {
            Ok(())
        } else {
            Err(SIGN_IN_LEADS_ELSEWHERE.to_owned())
        }
    }
}

/// Whether this command may change which hooks of Codex run.
pub(super) fn check_hooks_change() -> Result<(), ProviderRefusal> {
    if installed().is_some() && !is_from_own_device() {
        return Err(ProviderRefusal::NotAllowed(HOOKS.to_owned()));
    }
    Ok(())
}

impl Before {
    /// Whether the accounts may become `instances` with `secrets`. Call it before anything is saved.
    pub(super) fn admit(
        self,
        data_dir: &Path,
        instances: &[ProviderInstance],
        secrets: &Secrets,
    ) -> Result<Change, ProviderRefusal> {
        let old: BTreeMap<_, _> = guarded_by_id(&self.instances, &self.secrets);
        let new: BTreeMap<_, _> = guarded_by_id(instances, secrets);
        let changed = |id: &&String| old.get(*id) != new.get(*id);
        let mut accounts: Vec<String> = (old.keys().chain(new.keys()))
            .filter(changed)
            .cloned()
            .collect();
        accounts.sort();
        accounts.dedup();
        let by_person = is_from_own_device();
        if !by_person {
            let is_free = |id: &String| match (old.get(id), new.get(id)) {
                // A new account that names nothing of its own.
                (None, Some(new)) => new.is_empty(),
                (Some(_), Some(_)) => false,
                (_, None) => true,
            };
            if !accounts.iter().all(is_free) {
                let text = format!("{NOT_FROM_HERE} {WHERE}.");
                return Err(ProviderRefusal::NotAllowed(text));
            }
        }
        let is_removed = accounts.iter().any(|id| !new.contains_key(id));
        let mut chosen = None;
        if by_person || is_removed {
            // Both at this moment, so that only the settings can differ and not what lies on the disk.
            let then = by_account(data_dir, &self.instances, self.secrets.clone());
            let now = by_account(data_dir, instances, secrets.clone());
            if by_person {
                chosen = Some(only_new(&accounts, &then, &now));
            } else if (now.iter()).any(|(id, now)| {
                !accounts.contains(id) && then.get(id).is_none_or(|then| !is_same(then, now))
            }) {
                let text = format!("{REMOVES_FOR_OTHERS} {WHERE}.");
                return Err(ProviderRefusal::NotAllowed(text));
            }
        }
        Ok(Change {
            fence: self.fence,
            change: AccountChange { accounts, chosen },
        })
    }
}

impl Change {
    /// The change is saved, so the fence goes by it from now on. Call it before anything can start with the new settings.
    /// Gives the reasons, for the person, why GOAT does not use something of it.
    pub(super) fn take_over(self) -> Option<String> {
        if self.change.accounts.is_empty() {
            return None;
        }
        let reasons = self.fence.accounts_changed(&self.change);
        told(&reasons).map(|reasons| format!("The change is saved. {reasons}"))
    }
}

/// Reasons as one text. None when there is none.
pub(super) fn told(reasons: &[ProgramRefusal]) -> Option<String> {
    let reasons: Vec<String> = reasons.iter().map(ProgramRefusal::to_string).collect();
    (!reasons.is_empty()).then(|| reasons.join(" "))
}

/// The settings of one account that decide what it runs and reads, with their values. Never shown to anybody.
type Guarded<'a> = BTreeMap<(Of, &'a str), Option<&'a str>>;

/// A variable can have the name of a setting.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Of {
    Setting,
    Variable,
}

fn guarded<'a>(
    instance: &'a ProviderInstance,
    values: Option<&'a BTreeMap<String, String>>,
) -> Guarded<'a> {
    let value = |name: &str| Some(values?.get(name)?.as_str());
    let is_guarded = |key: &str| !OPEN_TO_ALL.contains(&key);
    // The registry says which command this name stands for.
    let agent = (instance.acp_agent_id.as_deref()).filter(|_| instance.driver == ACP_REGISTRY);
    let config = (instance.config.iter())
        .filter(|(key, _)| is_guarded(key))
        .map(|(key, value)| ((Of::Setting, key.as_str()), Some(value.as_str())));
    let secret = (instance.secret_config.iter())
        .filter(|key| is_guarded(key))
        .map(|key| {
            let stored = secret_config_storage_key(key);
            ((Of::Setting, key.as_str()), value(&stored))
        });
    let variables =
        (instance.environment.iter()).map(|name| ((Of::Variable, name.as_str()), value(name)));
    (agent
        .map(|agent| ((Of::Setting, "acpAgentId"), Some(agent)))
        .into_iter())
    .chain(config)
    .chain(secret)
    .chain(variables)
    .collect()
}

fn guarded_by_id<'a>(
    instances: &'a [ProviderInstance],
    secrets: &'a Secrets,
) -> BTreeMap<String, Guarded<'a>> {
    let of = |instance: &'a ProviderInstance| {
        let values = secrets.get(&instance.instance_id);
        (instance.instance_id.clone(), guarded(instance, values))
    };
    instances.iter().map(of).collect()
}

/// What the settings of `accounts` name now and did not name before.
fn only_new(
    accounts: &[String],
    then: &BTreeMap<String, Chosen>,
    now: &BTreeMap<String, Chosen>,
) -> Chosen {
    let new = |of: fn(&Chosen) -> &Vec<Choice>| -> Vec<Choice> {
        let of_one = |id: &String| {
            let old = then.get(id).map(of);
            let is_new = move |choice: &&Choice| {
                old.is_none_or(|old| !old.iter().any(|old| old.path == choice.path))
            };
            now.get(id).map(of).into_iter().flatten().filter(is_new)
        };
        accounts.iter().flat_map(of_one).cloned().collect()
    };
    Chosen {
        programs: new(|chosen| &chosen.programs),
        arguments: new(|chosen| &chosen.arguments),
        homes: new(|chosen| &chosen.homes),
        settings: new(|chosen| &chosen.settings),
        ..Chosen::default()
    }
}

/// Whether an account names the same things and is refused as before. The words of a refusal can name another account.
fn is_same(then: &Chosen, now: &Chosen) -> bool {
    (&then.programs, &then.arguments, &then.homes) == (&now.programs, &now.arguments, &now.homes)
        && then.refused.is_empty() == now.refused.is_empty()
}

#[cfg(all(test, unix))]
#[path = "fence_change_tests.rs"]
mod tests;
