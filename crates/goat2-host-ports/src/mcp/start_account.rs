//! Which account a thread or task starts on. The machine that runs it decides: a named account is only checked, and
//! an omitted one is chosen among the provider's accounts that can take work.

use goat2_contracts::{AccountSelector, ModelSelection, ProviderInstanceId};
use serde_json::json;

use crate::api::{ErrorCode, LaunchModelSelection, SurfaceResult};
use crate::providers::Providers;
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
    providers: &Providers,
    base: &ModelSelection,
    asked: Option<LaunchModelSelection>,
) -> StartAccount {
    let asked = asked.unwrap_or_default();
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
                instance_id: ProviderInstanceId::new(driver.clone()),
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
    let code = match refusal.reason {
        "provider_unavailable" => ErrorCode::Unavailable,
        _ => ErrorCode::FailedPrecondition,
    };
    let answer = SurfaceResult::err(code, refusal.reason, refusal.message, refusal.retryable);
    match (answer, refusal.retry_at) {
        (SurfaceResult::Error { error }, Some(at)) => SurfaceResult::Error {
            error: error.with_details(json!({ "retryAt": at })),
        },
        (answer, _) => answer,
    }
}

impl StartAccount {
    /// Whether the start waits for the first check of the accounts: there is a choice to make and nothing is known yet.
    pub fn needs_first_check(&self, providers: &Providers) -> bool {
        let Some(selector) = &self.selector else {
            return false;
        };
        let choices = providers
            .instance_ids()
            .into_iter()
            .filter_map(|id| providers.instance(&id))
            .filter(|i| i.enabled && i.driver == selector.driver)
            .count();
        choices > 1 && providers.current().is_none()
    }
}

/// The selection the start runs with on this machine. runs: a run starts at once, so a named account has to be signed
/// in; a thread without a first message can wait for that. Writes no setting.
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' answer type
pub async fn resolve_start(
    providers: &Providers,
    start: StartAccount,
    runs: bool,
) -> Result<ModelSelection, SurfaceResult> {
    let mut selection = start.selection;
    if start.named {
        let id = selection.instance_id.as_str();
        providers
            .check_named_account(id)
            .and_then(|()| {
                if runs {
                    providers.check_signed_in(id)
                } else {
                    Ok(())
                }
            })
            .map_err(account_refused)?;
    }
    if let Some(selector) = &start.selector {
        let chosen = providers
            .select_omitted_account(selector, Some(&selection.model))
            .map_err(account_refused)?;
        selection.instance_id = ProviderInstanceId::new(chosen);
        if selection.model == ANY_MODEL
            && let Some(model) = providers.default_model(selection.instance_id.as_str())
        {
            selection.model = model;
        }
    }
    if runs {
        let id = selection.instance_id.as_str();
        let not_held = providers.check_not_held(id).await;
        not_held.map_err(account_refused)?;
    }
    Ok(selection)
}
