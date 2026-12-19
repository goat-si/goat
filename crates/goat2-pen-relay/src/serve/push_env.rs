//! Push from the environment (`relaypush.go`): the relay's push service built from the `PEN_APNS_*`, `PEN_FCM_*` and
//! `PEN_PUSH_STORE_PATH` variables (file paths for key material), read when the relay starts. With none set the relay
//! serves no `/v1/push/*` routes. A half-configured provider or unreadable key material is an error, so a relay never
//! runs believing it delivers when it cannot. Messages name variables, never values.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use super::LogSink;
use crate::Error;
use crate::extensions::push::apns::{ApnsConfig, ApnsProvider, load_apns_key_file};
use crate::extensions::push::fcm::{FcmConfig, FcmProvider, load_fcm_credentials_file};
use crate::extensions::push::provider::{PUSH_PLATFORM_ANDROID, PUSH_PLATFORM_IOS, PushProvider};
use crate::extensions::push::service::{PushConfig, PushService};

/// Reads an environment variable: empty when unset (Go's `os.Getenv`).
pub type Getenv = Arc<dyn Fn(&str) -> String + Send + Sync>;

pub const ENV_APNS_KEY_PATH: &str = "PEN_APNS_KEY_PATH";
pub const ENV_APNS_KEY_ID: &str = "PEN_APNS_KEY_ID";
pub const ENV_APNS_TEAM_ID: &str = "PEN_APNS_TEAM_ID";
pub const ENV_APNS_TOPIC: &str = "PEN_APNS_TOPIC";
pub const ENV_FCM_CREDENTIALS_PATH: &str = "PEN_FCM_CREDENTIALS_PATH";
pub const ENV_FCM_PROJECT_ID: &str = "PEN_FCM_PROJECT_ID";
pub const ENV_PUSH_STORE_PATH: &str = "PEN_PUSH_STORE_PATH";

fn config(msg: String) -> Error {
    Error::Config(msg)
}

/// `pushFromEnv`: `None` when no push variable is set. Must run inside a tokio runtime (the service starts its
/// workers there).
pub fn push_from_env(
    getenv: &Getenv,
    log: Option<&LogSink>,
) -> Result<Option<Arc<PushService>>, Error> {
    let get = |k: &str| getenv(k).trim().to_owned();
    let mut providers: HashMap<String, Arc<dyn PushProvider>> = HashMap::new();

    let apns = [
        ENV_APNS_KEY_PATH,
        ENV_APNS_KEY_ID,
        ENV_APNS_TEAM_ID,
        ENV_APNS_TOPIC,
    ];
    let (set, missing): (Vec<&str>, Vec<&str>) = apns.iter().partition(|k| !get(k).is_empty());
    if !set.is_empty() && !missing.is_empty() {
        return Err(config(format!(
            "APNs push needs {} (missing {})",
            apns.join(", "),
            missing.join(", ")
        )));
    }
    if set.len() == apns.len() {
        let key = load_apns_key_file(get(ENV_APNS_KEY_PATH))
            .map_err(|e| config(format!("{ENV_APNS_KEY_PATH}: {e}")))?;
        let p = ApnsProvider::new(ApnsConfig {
            key_pem: key,
            key_id: get(ENV_APNS_KEY_ID),
            team_id: get(ENV_APNS_TEAM_ID),
            topic: get(ENV_APNS_TOPIC),
            ..ApnsConfig::default()
        })
        .map_err(|e| config(format!("APNs push: {e}")))?;
        providers.insert(PUSH_PLATFORM_IOS.to_owned(), Arc::new(p));
    }

    let creds = get(ENV_FCM_CREDENTIALS_PATH);
    if !creds.is_empty() {
        let json = load_fcm_credentials_file(&creds)
            .map_err(|e| config(format!("{ENV_FCM_CREDENTIALS_PATH}: {e}")))?;
        let p = FcmProvider::new(FcmConfig {
            credentials_json: json,
            project_id: get(ENV_FCM_PROJECT_ID),
            ..FcmConfig::default()
        })
        .map_err(|e| config(format!("FCM push: {e}")))?;
        providers.insert(PUSH_PLATFORM_ANDROID.to_owned(), Arc::new(p));
    } else if !get(ENV_FCM_PROJECT_ID).is_empty() {
        return Err(config(format!(
            "FCM push: {ENV_FCM_PROJECT_ID} needs {ENV_FCM_CREDENTIALS_PATH}"
        )));
    }

    let store = get(ENV_PUSH_STORE_PATH);
    if providers.is_empty() && store.is_empty() {
        return Ok(None);
    }
    // Device ownership and delete tombstones are what stop hijack and replay; a delivering relay must keep them
    // across restarts and crashes.
    if !providers.is_empty() && store.is_empty() {
        return Err(config(format!(
            "push delivery needs {ENV_PUSH_STORE_PATH} (device ownership and replay state must survive a restart)"
        )));
    }
    let (apns_on, fcm_on) = (
        providers.contains_key(PUSH_PLATFORM_IOS),
        providers.contains_key(PUSH_PLATFORM_ANDROID),
    );
    let service = PushService::new(PushConfig {
        providers,
        store_path: (!store.is_empty()).then(|| PathBuf::from(&store)),
        log: log.cloned(),
        ..PushConfig::default()
    })?;
    if let Some(log) = log {
        log(&format!(
            "goat2-pen relay: push on (apns={apns_on} fcm={fcm_on} persistent={})",
            !store.is_empty()
        ));
    }
    Ok(Some(Arc::new(service)))
}

#[cfg(test)]
mod tests;
