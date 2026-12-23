//! Track 6A-2: the host's own blocked browser host check, before a tab call leaves the host.
//!
//! The desktop and headless egress guards enforce the list on every request a page makes; this check refuses earlier
//! and names the reason: a URL the call would load (open, navigate, select by url, fetch, a credential origin) or the
//! page the named tab was last seen on. Closing a tab on a blocked host stays allowed.

use super::*;
use goat2_contracts::blocked_browser_hosts::url_is_blocked;

/// The refusal for a call that would reach a blocked host, or None.
pub(super) fn refusal(
    hosts: &[String],
    request: &ScreenTabRequest,
    tab_url: Option<&str>,
) -> Option<Value> {
    if hosts.is_empty() {
        return None;
    }
    let blocked_target = match request {
        ScreenTabRequest::Open { url }
        | ScreenTabRequest::OpenWithProfile { url, .. }
        | ScreenTabRequest::OpenInEngine { url, .. }
        | ScreenTabRequest::Navigate { url, .. }
        | ScreenTabRequest::Fetch { url, .. }
        | ScreenTabRequest::SelectTab { url: Some(url), .. } => url_is_blocked(url.as_str(), hosts),
        ScreenTabRequest::ClaimExternalTab {
            expected_url,
            expected_origin,
            ..
        } => {
            expected_url
                .as_ref()
                .is_some_and(|u| url_is_blocked(u.as_str(), hosts))
                || expected_origin
                    .as_ref()
                    .is_some_and(|u| url_is_blocked(u.as_str(), hosts))
        }
        ScreenTabRequest::FillSecret { origin, .. }
        | ScreenTabRequest::FillLogin { origin, .. }
        | ScreenTabRequest::FillCard { origin, .. } => url_is_blocked(origin.as_str(), hosts),
        _ => false,
    };
    let fenced_tab = !matches!(request, ScreenTabRequest::Close { .. })
        && tab_url.is_some_and(|url| url_is_blocked(url, hosts));
    (blocked_target || fenced_tab).then(blocked)
}

/// A person blocked this host; nothing was sent, and retrying or another URL form does not help.
pub(super) fn blocked() -> Value {
    json!({"error":{
        "code":"blocked_host",
        "message":"A person blocked this browser host for agents on this computer; nothing was sent.",
        "nextStep":"Do not try another address for the same site. Ask the person, who can remove the host from Blocked browser hosts in this computer's Settings.",
        "effectStarted":false,
        "nothingSent":true
    }})
}

/// clearStorage on a page whose origin is an identity-provider sign-in or payment host (or a parent
/// domain of one), or None. The desktop and the headless browser check the live origin again.
pub(super) fn protected_storage_refusal(
    request: &ScreenTabRequest,
    tab_url: Option<&str>,
) -> Option<Value> {
    if !matches!(request, ScreenTabRequest::ClearStorage { .. }) {
        return None;
    }
    tab_url
        .is_some_and(crate::direct_cdp::ops_extra::protected_storage_origin)
        .then(|| {
            json!({"error":{
                "code":"blocked_host",
                "message":"clearStorage never clears identity-provider sign-in or payment origins: their cookies keep the person signed in; nothing was sent.",
                "nextStep":"Clear storage only on the app's own origin. To test a signed-out state, open the app in a fresh profile with screen.openTab({ url, incognito: true }).",
                "effectStarted":false,
                "nothingSent":true
            }})
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::ThreadId;
    use goat2_contracts::screen_relay::{
        ScreenRelayTabId, ScreenRelayUrl, ScreenTabHistoryDirection,
    };

    fn tab() -> ScreenTabRef {
        ScreenTabRef {
            thread_id: ThreadId::new("env:t"),
            tab_id: ScreenRelayTabId::new("tab").unwrap(),
            generation: 1,
        }
    }
    fn url(u: &str) -> ScreenRelayUrl {
        ScreenRelayUrl::new(u).unwrap()
    }

    #[test]
    fn refuses_urls_and_pages_on_blocked_hosts_but_lets_a_tab_close() {
        let hosts = vec!["example.com".to_owned()];
        let open = ScreenTabRequest::Open {
            url: url("https://www.example.com/"),
        };
        let navigate = ScreenTabRequest::Navigate {
            tab_ref: tab(),
            url: url("https://example.com/a"),
        };
        let back = ScreenTabRequest::History {
            tab_ref: tab(),
            direction: ScreenTabHistoryDirection::Back,
        };
        let close = ScreenTabRequest::Close {
            tab_ref: tab(),
            by_person: None,
        };
        let blocked = |r: &ScreenTabRequest, page: Option<&str>| {
            refusal(&hosts, r, page).map(|v| v["error"]["code"].clone())
        };
        assert_eq!(blocked(&open, None), Some(json!("blocked_host")));
        assert_eq!(
            blocked(&navigate, Some("https://other.org/")),
            Some(json!("blocked_host"))
        );
        assert_eq!(
            blocked(&back, Some("https://login.example.com/")),
            Some(json!("blocked_host"))
        );
        assert_eq!(blocked(&back, Some("https://other.org/")), None);
        assert_eq!(
            blocked(&close, Some("https://login.example.com/")),
            None,
            "closing stays allowed"
        );
        assert_eq!(
            refusal(&[], &open, None),
            None,
            "an empty list blocks nothing"
        );
        assert_eq!(blocked_body()["error"]["nothingSent"], json!(true));
        // ClaimExternalTab must check BOTH expected_url and expected_origin (R1 P1-1).
        let claim_blocked_origin = ScreenTabRequest::ClaimExternalTab {
            engine: goat2_contracts::BrowserEngine::Chrome,
            tab_id: ScreenRelayTabId::new("42").unwrap(),
            profile: None,
            expected_url: Some(url("https://allowed.org/page")),
            expected_origin: Some(url("https://www.example.com")),
            mention_id: None,
        };
        assert_eq!(
            blocked(&claim_blocked_origin, None),
            Some(json!("blocked_host"))
        );
    }

    fn blocked_body() -> Value {
        super::blocked()
    }
}
