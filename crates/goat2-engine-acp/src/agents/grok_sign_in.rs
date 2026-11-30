//! Grok in-app xAI API key sign-in and sign-out, ported from GOAT v1
//! (`packages/provider-grok/src/server/auth.ts:77-240`, `driver.ts:188-241`).
//!
//! The user pastes an xAI API key into a secret `credentials` interaction (`api-key` / `apiKey`).
//! GOAT verifies it against `https://api.x.ai/v1/models` with a bearer token, then stores it
//! atomically in the instance's private 0600 credential file. Sign-out deletes the stored key.
//! The key is never echoed in logs, auth state, or error messages.

use std::time::Duration;

use goat2_contracts::{
    CredentialOwner, ProviderAuthMethod, ProviderAuthMethodType, ProviderAuthPhase,
    ProviderAuthResponse, ProviderAuthState, ProviderCredentialField, ProviderSetup,
};
use goat2_engine_api::{EngineError, ProviderTarget};
use tokio::sync::mpsc;

use super::grok_auth::{GROK_API_KEY_ENV, resolve_key};
use crate::engine::AcpEngineFactory;

/// v1 `auth.ts:23-24`.
pub const API_KEY_METHOD_ID: &str = "api-key";
pub const API_KEY_FIELD: &str = "apiKey";

const VERIFY_TIMEOUT: Duration = Duration::from_secs(15);
const ENV_OVERRIDES_START: &str =
    "Remove XAI_API_KEY from this provider's environment before saving a key here.";
const ENV_OVERRIDES_SAVING: &str = "XAI_API_KEY overrides this key; remove it before saving.";
const VERIFY_FAILED: &str = "Could not verify the Grok API key. Try again.";
const SAVE_FAILED: &str = "Could not save the Grok API key. Try again.";
const LOGOUT_ENV_ONLY: &str =
    "Remove XAI_API_KEY from this provider's environment to disconnect it.";
const LOGOUT_REMOVE_FAILED: &str = "Could not remove the stored Grok API key. Try again.";
const LOGOUT_STILL_ENV: &str =
    "Removed the saved API key. XAI_API_KEY in this provider's environment still signs Grok in.";

/// v1 `withGrokAuthPresentation` (`auth.ts:87-90`).
pub fn setup() -> ProviderSetup {
    ProviderSetup {
        can_authenticate: true,
        can_install: false,
        documentation_url: None,
    }
}

/// v1 `makeGrokAuth` methods (`auth.ts:118-125`).
pub fn methods() -> Vec<ProviderAuthMethod> {
    vec![ProviderAuthMethod {
        id: API_KEY_METHOD_ID.to_owned(),
        account_email: None,
        can_remove: None,
        name: "xAI API key".to_owned(),
        description: Some(
            "Paste an API key from the xAI console. It stays on this server.".to_owned(),
        ),
        r#type: ProviderAuthMethodType::Credentials,
    }]
}

/// True when the instance's effective environment (instance variables over host environment)
/// carries a non-blank `XAI_API_KEY`. An explicit blank instance override masks an inherited key.
pub(crate) fn merged_env_has_key(target: &ProviderTarget) -> bool {
    let set = target
        .launch
        .as_ref()
        .and_then(|launch| launch.env.get(GROK_API_KEY_ENV))
        .map(String::as_str);
    resolve_key(set, std::env::var(GROK_API_KEY_ENV).ok(), None).0
}

/// Start an in-app xAI API key sign-in flow for `target` (v1 `makeGrokAuth`, `auth.ts:127-208`).
pub fn start(
    factory: &AcpEngineFactory,
    target: &ProviderTarget,
    method_id: Option<String>,
    updates: mpsc::UnboundedSender<ProviderAuthState>,
) -> Result<ProviderAuthState, EngineError> {
    let auth = factory
        .flavor()
        .grok_auth()
        .ok_or_else(|| EngineError::Unsupported("auth_start".into()))?;
    if method_id
        .as_deref()
        .is_some_and(|id| id != API_KEY_METHOD_ID)
    {
        return Err(EngineError::Unsupported(
            "The provider did not advertise this sign-in method.".into(),
        ));
    }
    if merged_env_has_key(target) {
        return Err(EngineError::Unavailable(ENV_OVERRIDES_START.to_owned()));
    }
    let target = target.clone();
    let instance_id = target.instance_id.clone();
    let flows = auth.flows();
    Ok(flows.start_with_owner(
        &instance_id,
        methods(),
        Some(CredentialOwner::T3),
        updates,
        move |flow| async move {
            let mut values = flow
                .ask_credentials_with(
                    API_KEY_METHOD_ID,
                    vec![ProviderCredentialField {
                        name: API_KEY_FIELD.to_owned(),
                        label: "API key".to_owned(),
                        secret: true,
                    }],
                )
                .await?;
            let key = values
                .remove(API_KEY_FIELD)
                .map(|v| v.trim().to_owned())
                .unwrap_or_default();
            if key.is_empty() {
                return Err("Enter an API key to continue.".to_owned());
            }
            flow.verifying();
            if merged_env_has_key(&target) {
                return Err(ENV_OVERRIDES_SAVING.to_owned());
            }
            verify_api_key(auth.verify_endpoint(), &key).await?;
            if merged_env_has_key(&target) {
                return Err(ENV_OVERRIDES_SAVING.to_owned());
            }
            auth.save_key(target.instance_id.as_str(), &key)
                .map_err(|_| SAVE_FAILED.to_owned())?;
            Ok(())
        },
    ))
}

pub fn respond(
    factory: &AcpEngineFactory,
    target: &ProviderTarget,
    flow_id: &str,
    interaction_id: &str,
    response: ProviderAuthResponse,
) -> Result<ProviderAuthState, EngineError> {
    let auth = factory
        .flavor()
        .grok_auth()
        .ok_or_else(|| EngineError::Unsupported("auth_respond".into()))?;
    auth.flows().respond(
        target.instance_id.as_str(),
        flow_id,
        interaction_id,
        response,
    )
}

pub fn cancel(
    factory: &AcpEngineFactory,
    target: &ProviderTarget,
    flow_id: &str,
) -> Result<ProviderAuthState, EngineError> {
    let auth = factory
        .flavor()
        .grok_auth()
        .ok_or_else(|| EngineError::Unsupported("auth_cancel".into()))?;
    auth.flows().cancel(target.instance_id.as_str(), flow_id)
}

/// Remove the instance's stored xAI API key (v1 `makeGrokAuth.logout`, `auth.ts:209-237`).
pub fn logout(
    factory: &AcpEngineFactory,
    target: &ProviderTarget,
) -> Result<ProviderAuthState, EngineError> {
    let auth = factory
        .flavor()
        .grok_auth()
        .ok_or_else(|| EngineError::Unsupported("auth_logout".into()))?;
    let instance_id = target.instance_id.as_str();
    auth.flows().end(instance_id);
    let has_stored = auth.has_key(instance_id);
    let has_env = merged_env_has_key(target);
    if !has_stored && has_env {
        return Err(EngineError::Unavailable(LOGOUT_ENV_ONLY.to_owned()));
    }
    if has_stored {
        auth.remove_key(instance_id)
            .map_err(|_| EngineError::Unavailable(LOGOUT_REMOVE_FAILED.to_owned()))?;
    }
    Ok(ProviderAuthState {
        instance_id: target.instance_id.clone(),
        phase: ProviderAuthPhase::Idle,
        flow_id: None,
        authorization_url: None,
        expires_at: None,
        message: Some(if has_env {
            LOGOUT_STILL_ENV.to_owned()
        } else {
            "Signed out.".to_owned()
        }),
        methods: Some(methods()),
        interaction: None,
        credential_owner: Some(CredentialOwner::T3),
    })
}

/// Verify `key` with `GET <endpoint>` + `Authorization: Bearer <key>` (v1 `driver.ts:192-219`).
/// Never includes the key or upstream response body in the returned error.
pub(crate) async fn verify_api_key(endpoint: &str, key: &str) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .timeout(VERIFY_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| VERIFY_FAILED.to_owned())?;
    let response = client
        .get(endpoint)
        .bearer_auth(key)
        .send()
        .await
        .map_err(|_| VERIFY_FAILED.to_owned())?;
    if response.status().is_success() {
        Ok(())
    } else {
        Err(VERIFY_FAILED.to_owned())
    }
}
