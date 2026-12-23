//! Which account a thread or task starts on. The machine that runs it decides: a named account is only checked, and
//! an omitted one is chosen among the provider's accounts that can take work.

use goat2_contracts::AccountSelector;

use super::*;
use crate::api::LaunchModelSelection;
use crate::providers::account_start::AccountRefusal;

/// What a start asks for, before the machine that runs it has decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartAccount {
    /// The named account, or the one an omitted account falls back to on a machine that cannot choose.
    pub selection: ModelSelection,
    /// The provider to choose an account of. None when one was named, or when there is nothing to choose between.
    pub selector: Option<AccountSelector>,
    pub named: bool,
}

/// The model name that leaves the choice to the account.
const ANY_MODEL: &str = "default";

/// asked over base, the selection the start would inherit.
pub fn asked_start(
    host: &Host,
    base: &ModelSelection,
    asked: Option<LaunchModelSelection>,
) -> StartAccount {
    let asked = asked.unwrap_or_default();
    let providers = &host.inner.providers;
    if let Some(instance_id) = asked.instance_id {
        let selection = ModelSelection {
            instance_id,
            model: asked.model.unwrap_or_else(|| ANY_MODEL.to_owned()),
            options: asked.options,
        };
        return StartAccount {
            selection: crate::api::child_options::launch_selection(Some(base), selection),
            selector: None,
            named: true,
        };
    }
    let own = providers.account_selector_of(base.instance_id.as_str());
    if let Some(driver) = asked.driver
        && own.as_ref().is_none_or(|own| own.driver != driver)
    {
        return StartAccount {
            selection: ModelSelection {
                instance_id: goat2_contracts::ProviderInstanceId::new(driver.clone()),
                model: asked.model.unwrap_or_else(|| ANY_MODEL.to_owned()),
                options: asked.options,
            },
            selector: Some(AccountSelector::driver(&driver)),
            named: false,
        };
    }
    let model = asked.model.unwrap_or_else(|| base.model.clone());
    let selection = ModelSelection {
        instance_id: base.instance_id.clone(),
        model,
        options: asked.options,
    };
    StartAccount {
        selection: crate::api::child_options::launch_selection(Some(base), selection),
        selector: own,
        named: false,
    }
}

pub fn account_refused(refusal: AccountRefusal) -> SurfaceResult {
    let paused = refusal.reason == "account_paused";
    let code = if paused {
        ErrorCode::FailedPrecondition
    } else {
        ErrorCode::Unavailable
    };
    let retryable = refusal.retry_at.is_some();
    let answer = SurfaceResult::err(code, refusal.reason, refusal.message, retryable);
    match (answer, refusal.retry_at) {
        (SurfaceResult::Error { error }, Some(at)) => SurfaceResult::Error {
            error: error.with_details(json!({ "retryAt": at })),
        },
        (answer, _) => answer,
    }
}

/// Waits for the first check of the accounts when there is a choice to make and nothing is known yet. Called before
/// any fence is taken.
pub async fn accounts_ready(host: &Host, start: &StartAccount) {
    let Some(selector) = &start.selector else {
        return;
    };
    let providers = &host.inner.providers;
    let choices = providers
        .instance_ids()
        .into_iter()
        .filter_map(|id| providers.instance(&id))
        .filter(|i| i.enabled && i.driver == selector.driver)
        .count();
    if choices > 1 && providers.current().is_none() {
        let _ = host
            .providers_ready(crate::providers::FIRST_LIST_WAIT)
            .await;
    }
}

/// The selection the start runs with on this machine. Writes no setting.
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' answer type
pub fn resolve_start(host: &Host, start: StartAccount) -> Result<ModelSelection, SurfaceResult> {
    let providers = &host.inner.providers;
    let mut selection = start.selection;
    if start.named {
        providers
            .check_named_account(selection.instance_id.as_str())
            .map_err(account_refused)?;
    }
    if let Some(selector) = &start.selector {
        let chosen = providers
            .select_omitted_account(selector, Some(&selection.model))
            .map_err(account_refused)?;
        selection.instance_id = goat2_contracts::ProviderInstanceId::new(chosen);
        if selection.model == ANY_MODEL
            && let Some(model) = providers.default_model(selection.instance_id.as_str())
        {
            selection.model = model;
        }
    }
    Ok(selection)
}
