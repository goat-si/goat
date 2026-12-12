//! Finishing Codex's ChatGPT browser sign-in with a pasted or relayed callback address
//! (v1 `provider.auth.complete`, `CodexChatGptAuth.ts` `codexCallbackUrl` at 916b5ccc1b).
//!
//! Delegates strict URL validation, constant-time state verification, and zero-TOCTOU post-connect
//! socket ownership proof to `goat2_engine_api::loopback_callback` so Codex's callback code is
//! never delivered to an unrelated local service or port squatter.

pub(crate) use goat2_engine_api::loopback_callback::{ListenerOwner, LoopbackCallback};

/// The loopback callback a Codex sign-in URL names (its `redirect_uri` and non-empty `state`),
/// when it names one.
pub(crate) fn loopback_callback(auth_url: &str) -> Option<LoopbackCallback> {
    goat2_engine_api::loopback_callback::parse_loopback_callback(auth_url, true)
}

/// The request target (path and query) for a pasted address that belongs to `callback`.
/// ChatGPT may append a bounded suffix to `state` (which Codex's login server strips and checks).
pub(crate) fn checked_target(pasted: &str, callback: &LoopbackCallback) -> Option<String> {
    goat2_engine_api::loopback_callback::checked_target(pasted, callback)
}

/// Send the checked `target` to Codex's login server on `callback`'s port. When `owner` is
/// provided (production default), proves the connected peer 4-tuple belongs to Codex's process
/// group before writing any byte (and re-proves on any same-port redirect).
pub(crate) async fn deliver(
    callback: &LoopbackCallback,
    target: &str,
    owner: Option<ListenerOwner>,
) -> Result<(), ()> {
    match owner {
        Some(owner) => {
            goat2_engine_api::loopback_callback::deliver_to_owned_listener(callback, target, owner)
                .await
                .map_err(|_| ())
        }
        None => goat2_engine_api::loopback_callback::deliver_unverified(callback, target)
            .await
            .map_err(|_| ()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AUTH: &str = "https://auth.openai.com/oauth/authorize?client_id=app&redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fauth%2Fcallback&state=s1";

    #[test]
    fn the_sign_in_url_names_the_loopback_callback() {
        let cb = loopback_callback(AUTH).unwrap();
        assert_eq!(
            (cb.port, cb.path.as_str(), cb.state.as_str()),
            (1455, "/auth/callback", "s1")
        );
        // No redirect, a remote redirect, https, no state or two states: nothing to paste.
        for url in [
            "https://auth.openai.com/oauth/authorize?state=s1",
            "https://auth.openai.com/oauth/authorize?redirect_uri=http%3A%2F%2Fexample.org%2Fcb&state=s1",
            "https://auth.openai.com/oauth/authorize?redirect_uri=https%3A%2F%2Flocalhost%3A1455%2Fcb&state=s1",
            "https://auth.openai.com/oauth/authorize?redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fcb",
            "https://auth.openai.com/oauth/authorize?redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fcb&state=a&state=b",
        ] {
            assert_eq!(loopback_callback(url), None, "{url}");
        }
    }

    #[test]
    fn only_an_address_of_the_running_sign_in_is_sent() {
        let cb = loopback_callback(AUTH).unwrap();
        let good = "http://localhost:1455/auth/callback?code=c1&state=s1";
        assert_eq!(
            checked_target(good, &cb).as_deref(),
            Some("/auth/callback?code=c1&state=s1")
        );
        assert!(
            checked_target(
                " http://127.0.0.1:1455/auth/callback?state=s1&code=c1\n",
                &cb
            )
            .is_some()
        );
        // ChatGPT's onboarding suffix on the state: Codex checks the rest.
        assert!(
            checked_target(
                "http://localhost:1455/auth/callback?code=c1&state=s1_ls",
                &cb
            )
            .is_some()
        );
        for bad in [
            "http://localhost:1455/auth/callback?code=c1&state=other",
            "http://localhost:1455/auth/callback?code=c1",
            "http://localhost:1455/auth/callback?code=c1&state=s1&state=s1",
            "http://localhost:1455/auth/callback?code=&state=s1",
            "http://localhost:1455/auth/callback?code=a&code=b&state=s1",
            "http://localhost:1455/auth/callback?code=c1&state=s1&error=access_denied",
            "http://localhost:1456/auth/callback?code=c1&state=s1",
            "http://localhost:1455/other?code=c1&state=s1",
            "http://attacker.example:1455/auth/callback?code=c1&state=s1",
            "https://localhost:1455/auth/callback?code=c1&state=s1",
            "http://user@localhost:1455/auth/callback?code=c1&state=s1",
            "not a url",
        ] {
            assert_eq!(checked_target(bad, &cb), None, "{bad}");
        }
    }
}
