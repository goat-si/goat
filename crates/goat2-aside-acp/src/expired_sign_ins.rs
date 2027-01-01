//! Providers connected in Aside whose sign-in has expired, as a local turn found out.
//!
//! Aside keeps that state in its credentials file, which GOAT never opens, and its model lists do not show it.
//! The mark goes with a turn that works, or once Aside wrote that file again after the failure, as a new
//! sign-in does. Another provider's refresh also writes it. Then the next failed turn sets the mark again.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::catalog::{AsideCatalog, human_provider_label};
use crate::config::AsideAcpConfig;
use crate::errors::AsideError;
use crate::local_models::account_in_use;
use crate::state::StateStore;
use crate::steer::END_TURN;

const SIGN_IN_AGAIN: &str = "Sign in again";
/// Aside may still write the expired state itself right after the turn.
const SETTLE: Duration = Duration::from_secs(10);

/// The connected provider that Aside's error names, as in "The openai-codex sign-in has expired."
fn expired_provider(message: &str) -> Option<&str> {
    message.lines().find_map(|line| {
        let (provider, _) = line
            .trim()
            .strip_prefix("The ")?
            .split_once(" sign-in has expired")?;
        let is_id = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.');
        let named = (1..=48).contains(&provider.len()) && provider.bytes().all(is_id);
        (named && provider != "aside").then_some(provider)
    })
}

/// Keeps what a local turn says about the sign-in of a provider, and names it as the picker does.
/// A turn that ended well answers its text and stop reason.
pub(crate) fn after_turn(
    state: &StateStore,
    config: &AsideAcpConfig,
    model: &str,
    result: Result<(String, String), AsideError>,
) -> Result<(String, String), AsideError> {
    let Some((_, account)) = account_in_use(config) else {
        return result;
    };
    let keep = |provider: &str, since| {
        let _ = state.set_sign_in_expired(&format!("{account}/{provider}"), since);
    };
    match result {
        Ok(done) => {
            // A cancelled turn says nothing about the sign-in.
            if let Some((provider, _)) = model.split_once('/')
                && done.1 == END_TURN
            {
                keep(provider, None);
            }
            Ok(done)
        }
        Err(AsideError::Auth { message }) => {
            let Some(provider) = expired_provider(&message) else {
                return Err(AsideError::Auth { message });
            };
            keep(provider, Some(SystemTime::now()));
            let label = human_provider_label(provider, None);
            Err(AsideError::auth(format!(
                "The {label} sign-in has expired."
            )))
        }
        Err(error) => Err(error),
    }
}

/// Marks the sources in the list that need a new sign-in, so nobody picks their models.
pub(crate) fn mark(state: &StateStore, config: &AsideAcpConfig, catalog: &mut AsideCatalog) {
    let Some((home, account)) = account_in_use(config) else {
        return;
    };
    let expired = state.expired_sign_ins();
    if expired.is_empty() {
        return;
    }
    let file = home.join("u").join(&account).join("credentials.json");
    let written = file
        .symlink_metadata()
        .and_then(|meta| meta.modified())
        .ok();
    for source in &mut catalog.sources {
        let Some(since) = expired.get(&format!("{account}/{}", source.id)) else {
            continue;
        };
        let since = UNIX_EPOCH + Duration::from_millis(*since) + SETTLE;
        if written.is_none_or(|written| written <= since) {
            source.available = false;
            source.status = Some(SIGN_IN_AGAIN.to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_expired_provider_is_marked_until_a_turn_works_or_aside_signs_in_again() {
        let dir = tempfile::tempdir().expect("tempdir");
        let account = dir.path().join("u/1");
        std::fs::create_dir_all(&account).expect("account");
        let models = r#"{"providers":{"openai-codex":{"models":[{"id":"m"}]},"team":{"models":[{"id":"m"}]}}}"#;
        std::fs::write(account.join("models.json"), models).expect("models");
        let credentials = std::fs::File::create(account.join("credentials.json")).expect("file");
        let state = StateStore::new(dir.path().join("state"));
        let config = AsideAcpConfig {
            aside_home: Some(dir.path().to_path_buf()),
            account: Some("u1".to_owned()),
            ..AsideAcpConfig::for_test()
        };
        let blocked = |config: &AsideAcpConfig| {
            let local = crate::local_models::load_local_models(config);
            let mut catalog = AsideCatalog::fallback(None, None, local);
            mark(&state, config, &mut catalog);
            let sources = catalog.sources.into_iter().filter(|s| !s.available);
            sources
                .map(|s| (s.id, s.status.unwrap_or_default()))
                .collect::<Vec<_>>()
        };
        let turn = |config: &AsideAcpConfig, outcome: &str| {
            let result = match outcome {
                "end_turn" | "cancelled" => Ok((String::new(), outcome.to_owned())),
                error => Err(AsideError::classify(error)),
            };
            after_turn(&state, config, "openai-codex/m", result).map_err(|e| e.to_string())
        };
        let expired =
            "The openai-codex sign-in has expired. Sign in again, or choose another model.";
        let marked = [("openai-codex".to_owned(), SIGN_IN_AGAIN.to_owned())];

        for other in [
            "The aside sign-in has expired.",
            "Could not refresh the openai-codex sign-in (offline). Try again shortly.",
            "Cloud's openai-codex sign-in has expired.",
            "The me@example.com sign-in has expired.",
        ] {
            assert!(turn(&config, other).is_err());
            assert!(blocked(&config).is_empty(), "{other}");
        }
        // A token has its own account, and another account its own sign-ins.
        let token = AsideAcpConfig {
            api_token: Some("test-rc-token".to_owned()),
            ..config.clone()
        };
        assert!(turn(&token, expired).is_err());
        assert!(blocked(&config).is_empty());

        let said = turn(&config, expired).expect_err("expired");
        assert_eq!(said, "The ChatGPT sign-in has expired.");
        turn(&config, "cancelled").expect("cancelled");
        assert_eq!(blocked(&config), marked);
        turn(&config, "end_turn").expect("a turn that works");
        assert!(blocked(&config).is_empty());

        assert!(turn(&config, expired).is_err());
        assert_eq!(blocked(&config), marked);
        let later = SystemTime::now() + Duration::from_secs(60);
        credentials.set_modified(later).expect("a new sign-in");
        assert!(blocked(&config).is_empty());
    }
}
