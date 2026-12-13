//! PRD Part 4-2 2.2/2.3: pages only the person acts on.
//!
//! The immutable identity-provider and payment rules (goat2_host_secrets::blocked_hosts, already enforced on secret
//! fills and passkeys) plus federated sign-in requests and bot-challenge addresses mark a page as the person's:
//! - an identity-provider sign-in or consent page, an OAuth/OIDC authorization request or a SAML exchange on any host
//!   (origin tier B), and a CAPTCHA or bot challenge page, are an auth wall (`auth_wall`);
//! - a payment or checkout page is read-only (origin tier C, `read_only_origin`).
//!
//! On such a page the tab dispatcher refuses every call that could act on the page (click, typing, keys, set value,
//! select, drag, upload, evaluate, waitForFunction, dialog, route, clearStorage) before anything reaches the
//! browser, with needsHuman; observing, reading, waiting, navigating elsewhere and closing stay allowed. The vault
//! fills keep their own live-origin check (secret_fill.rs), so a login the person handed over can still be filled on
//! an ordinary sign-in form. A reply whose page is person-only carries an `authWall` note so the agent hands off at
//! once instead of guessing.
//!
//! The page is the one the browser last reported for the tab. The desktop does not report the URL after a navigate,
//! history step or click, so such a call marks the tab's URL stale, and the next call that could act on the page
//! first asks the browser where the tab is (as secret fills do). Local development hosts and private addresses are
//! exempt from the federated and challenge address rules, and documentation and developer subdomains of the fixed
//! hosts stay drivable.

use super::*;
use crate::secrets::{BlockedActionKind, BlockedHostCategory, HostAccessDecision, evaluate_url};
use url::{Host, Url};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HumanOnlyPage {
    SignIn,
    BotChallenge,
    Payment,
}

impl HumanOnlyPage {
    fn kind(self) -> &'static str {
        match self {
            Self::SignIn => "sign_in",
            Self::BotChallenge => "bot_challenge",
            Self::Payment => "payment",
        }
    }

    fn code(self) -> &'static str {
        match self {
            Self::SignIn | Self::BotChallenge => "auth_wall",
            Self::Payment => "read_only_origin",
        }
    }

    fn message(self) -> &'static str {
        match self {
            Self::SignIn => {
                "This page is an identity-provider sign-in or consent step; only the person acts on it."
            }
            Self::BotChallenge => {
                "This page shows a CAPTCHA or bot challenge; only the person acts on it."
            }
            Self::Payment => "This page is a payment or checkout page; agents only read it.",
        }
    }

    fn next_step(self) -> &'static str {
        match self {
            Self::SignIn => {
                "Ask the person to sign in in this tab, then observe it again. Never type credentials into it or try to get around it."
            }
            Self::BotChallenge => {
                "Ask the person to complete the challenge in this tab, then observe it again. Never try to solve or get around it."
            }
            Self::Payment => {
                "Ask the person to complete the payment step in this tab, then observe it again."
            }
        }
    }
}

/// Subdomains of a fixed identity-provider or payment host that serve documentation, not sign-in or checkout.
const DOC_SUBDOMAINS: &[&str] = &[
    "docs",
    "developer",
    "developers",
    "support",
    "status",
    "community",
    "help",
];

/// The kind of person-only page at this URL, or None.
pub(super) fn classify(url: &str) -> Option<HumanOnlyPage> {
    let parsed = Url::parse(url).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    let own_network =
        is_own_network(&parsed) || crate::screen::engines::routing::is_local_dev_url(url);
    if !own_network && is_bot_challenge(&parsed) {
        return Some(HumanOnlyPage::BotChallenge);
    }
    match evaluate_url(url, BlockedActionKind::BrowserAutomation) {
        HostAccessDecision::Blocked(_) if is_documentation(&parsed) => None,
        HostAccessDecision::Blocked(signal) => match signal.category {
            BlockedHostCategory::IdentityProvider => Some(HumanOnlyPage::SignIn),
            BlockedHostCategory::PaymentCheckout => Some(HumanOnlyPage::Payment),
            BlockedHostCategory::MalformedTarget => None,
        },
        HostAccessDecision::Allowed => {
            (!own_network && is_federated_sign_in(&parsed)).then_some(HumanOnlyPage::SignIn)
        }
    }
}

/// A private, link-local or unique-local address: a server on the person's own network.
fn is_own_network(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_private() || ip.is_link_local() || ip.is_loopback(),
        Some(Host::Ipv6(ip)) => {
            ip.is_loopback()
                || (ip.segments()[0] & 0xfe00) == 0xfc00
                || (ip.segments()[0] & 0xffc0) == 0xfe80
                || ip
                    .to_ipv4_mapped()
                    .is_some_and(|v4| v4.is_loopback() || v4.is_private())
        }
        _ => false,
    }
}

fn is_documentation(url: &Url) -> bool {
    let host = url.host_str().unwrap_or("").to_ascii_lowercase();
    let first_label = host.split('.').next().unwrap_or("");
    let path = url.path().to_ascii_lowercase();
    DOC_SUBDOMAINS.contains(&first_label) || path == "/docs" || path.starts_with("/docs/")
}

/// An OAuth 2.0 / OIDC authorization request, a SAML exchange or an AD FS sign-in, on any host.
fn is_federated_sign_in(url: &Url) -> bool {
    let has = |key: &str| url.query_pairs().any(|(k, _)| k.eq_ignore_ascii_case(key));
    (has("response_type") && has("client_id"))
        || has("SAMLRequest")
        || has("SAMLResponse")
        || url.path().to_ascii_lowercase().starts_with("/adfs/ls")
}

/// A page whose address is the challenge itself. A site that serves its own interstitial at its own URL is not
/// recognised here (its URL stays the site's after the person solves it).
fn is_bot_challenge(url: &Url) -> bool {
    let host = url
        .host_str()
        .unwrap_or("")
        .trim_end_matches('.')
        .to_ascii_lowercase();
    let under = |domain: &str| host == domain || host.ends_with(&format!(".{domain}"));
    let path = url.path();
    let recaptcha_frame =
        path.starts_with("/recaptcha/api2/") || path.starts_with("/recaptcha/enterprise/");
    under("challenges.cloudflare.com")
        || path.starts_with("/cdn-cgi/challenge-platform/")
        || (under("google.com") && (path.starts_with("/sorry/") || recaptcha_frame))
        || (under("recaptcha.net") && recaptcha_frame)
        || [
            "newassets.hcaptcha.com",
            "assets.hcaptcha.com",
            "imgs.hcaptcha.com",
        ]
        .contains(&host.as_str())
        || under("captcha-delivery.com")
        || under("arkoselabs.com")
        || under("funcaptcha.com")
}

/// Whether this call can only read the tab or leave its page, so it stays allowed on a person-only page. Every
/// method is listed, so a new one must be placed on a side.
fn reads_or_leaves(method: TabMethod) -> bool {
    match method {
        TabMethod::Open
        | TabMethod::Navigate
        | TabMethod::Back
        | TabMethod::Forward
        | TabMethod::Reload
        | TabMethod::Close
        | TabMethod::Observe
        | TabMethod::Logs
        | TabMethod::ListTabs
        | TabMethod::SelectTab
        | TabMethod::Claim
        | TabMethod::ClaimExternalTab
        | TabMethod::Keep
        | TabMethod::Status
        | TabMethod::ReadPage
        | TabMethod::Fetch
        | TabMethod::Screenshot
        | TabMethod::Hover
        | TabMethod::Scroll
        | TabMethod::SelectText
        | TabMethod::VerifyState
        | TabMethod::WaitFor
        | TabMethod::ReadSiteNote
        | TabMethod::WriteSiteNote
        | TabMethod::Emulate
        | TabMethod::Network
        | TabMethod::WsFrames
        | TabMethod::Analyze
        | TabMethod::Pdf
        | TabMethod::ExportHar
        | TabMethod::Unroute
        // The vault fills return before this check and keep their own live-origin check.
        | TabMethod::FillSecret
        | TabMethod::FillLogin
        | TabMethod::FillCard
        | TabMethod::FillOneTimeCode => true,
        TabMethod::Click
        | TabMethod::RightClick
        | TabMethod::TypeText
        | TabMethod::PressKey
        | TabMethod::SetValue
        | TabMethod::Select
        | TabMethod::Drag
        | TabMethod::Upload
        | TabMethod::Dialog
        | TabMethod::Evaluate
        | TabMethod::WaitForFunction
        | TabMethod::Route
        | TabMethod::ClearStorage
        | TabMethod::Batch => false,
    }
}

/// Calls after which the page may have moved without the desktop saying where (its replies carry no URL).
pub(super) fn may_navigate(method: TabMethod) -> bool {
    matches!(
        method,
        TabMethod::Navigate
            | TabMethod::Back
            | TabMethod::Forward
            | TabMethod::Reload
            | TabMethod::Click
            | TabMethod::RightClick
            | TabMethod::PressKey
            | TabMethod::Drag
            | TabMethod::Select
            | TabMethod::Upload
            | TabMethod::Dialog
            | TabMethod::Evaluate
            | TabMethod::WaitForFunction
    )
}

/// Whether this call must know the tab's current page before it goes out: it could act on the page, or the tab was
/// last seen on a tier A page.
pub(super) fn needs_current_page(method: TabMethod, last_url: Option<&str>) -> bool {
    !reads_or_leaves(method) || last_url.is_some_and(super::agent_url::is_tier_a)
}

/// When the tab's URL is stale, asks the browser where the tab is now and records it; None when the stored URL is
/// current or the browser gave none.
pub(super) async fn current_page_url(
    port: &dyn TabPort,
    thread: &goat2_contracts::ThreadId,
    deadline: Instant,
    tabs: &Mutex<crate::screen::child::Bindings>,
    minted: &Value,
    tab_ref: &ScreenTabRef,
) -> Result<Option<String>, (Value, bool)> {
    let id = minted.get("id").and_then(Value::as_str);
    let stale = id
        .and_then(|id| {
            tabs.lock()
                .unwrap_or_else(|e| e.into_inner())
                .tabs
                .get(id)
                .map(|stored| stored.url_stale)
        })
        .unwrap_or(false);
    if !stale {
        return Ok(None);
    }
    let status = ScreenTabRequest::Status {
        tab_ref: tab_ref.clone(),
    };
    let reply = send_and_unwrap(port, thread, status, deadline, false).await?;
    let Some(url) = verified_url_of(&reply.value).map(str::to_owned) else {
        return Ok(None);
    };
    if let Some(id) = id
        && let Some(stored) = tabs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .tabs
            .get_mut(id)
    {
        stored.last_url = Some(url.clone());
        stored.url_stale = false;
    }
    Ok(Some(url))
}

/// The refusal for a call that could act on a tab whose page is person-only, or None.
pub(super) fn refusal(method: TabMethod, page_url: Option<&str>) -> Option<Value> {
    if reads_or_leaves(method) {
        return None;
    }
    let page = classify(page_url?)?;
    Some(json!({"error":{
        "code":page.code(),
        "message":format!("{} Nothing was sent.", page.message()),
        "nextStep":page.next_step(),
        "effectStarted":false,
        "nothingSent":true,
        "needsHuman":true
    }}))
}

/// Adds an `authWall` note to a reply whose tab page is person-only (a fetch reply names the fetched resource, not
/// the tab's page, so it gets none).
pub(super) fn annotate(method: TabMethod, value: &mut Value) {
    if method == TabMethod::Fetch {
        return;
    }
    let Some(page) = verified_url_of(value).and_then(classify) else {
        return;
    };
    if let Some(obj) = value.as_object_mut() {
        obj.insert(
            "authWall".to_owned(),
            json!({"kind":page.kind(),"needsHuman":true,"message":page.message(),"nextStep":page.next_step()}),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_sign_in_challenge_and_payment_pages() {
        use HumanOnlyPage::*;
        for (url, want) in [
            (
                "https://accounts.google.com/v3/signin/identifier",
                Some(SignIn),
            ),
            (
                "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
                Some(SignIn),
            ),
            ("https://acme.okta.com/app/x/sso/saml", Some(SignIn)),
            ("https://github.com/login", Some(SignIn)),
            (
                "https://github.com/login/oauth/authorize?client_id=x",
                Some(SignIn),
            ),
            ("https://github.com/example/repo", None),
            (
                "https://sso.example.com/authorize?response_type=code&client_id=abc&redirect_uri=x",
                Some(SignIn),
            ),
            ("https://idp.example.com/sso?SAMLRequest=abc", Some(SignIn)),
            (
                "https://fs.example.com/adfs/ls/?wa=wsignin1.0",
                Some(SignIn),
            ),
            ("https://example.com/search?response_type=list", None),
            (
                "https://challenges.cloudflare.com/cdn-cgi/challenge-platform/h/b",
                Some(BotChallenge),
            ),
            (
                "https://shop.example.com/cdn-cgi/challenge-platform/h/g/orchestrate",
                Some(BotChallenge),
            ),
            ("https://shop.example.com/?__cf_chl_rt_tk=abc", None),
            (
                "https://www.google.com/sorry/index?continue=x",
                Some(BotChallenge),
            ),
            (
                "https://www.google.com/recaptcha/api2/anchor?k=x",
                Some(BotChallenge),
            ),
            ("https://www.google.com/recaptcha/admin", None),
            ("https://www.google.com/search?q=sorry", None),
            (
                "https://newassets.hcaptcha.com/captcha/v1",
                Some(BotChallenge),
            ),
            ("https://dashboard.hcaptcha.com/", None),
            ("https://checkout.stripe.com/c/pay/cs_test", Some(Payment)),
            ("https://www.paypal.com/checkoutnow", Some(Payment)),
            ("https://docs.stripe.com/payments", None),
            ("https://developer.paypal.com/api/rest/", None),
            ("https://auth0.com/docs/get-started", None),
            ("https://developer.okta.com/docs/", None),
            ("https://example.com/", None),
            ("http://localhost:3000/login", None),
            (
                "http://localhost:8080/realms/x/protocol/openid-connect/auth?response_type=code&client_id=dev",
                None,
            ),
            (
                "http://192.168.1.10:8080/authorize?response_type=code&client_id=dev",
                None,
            ),
            ("http://app.test/cdn-cgi/challenge-platform/h/b", None),
            ("about:blank", None),
            ("not a url", None),
        ] {
            assert_eq!(classify(url), want, "{url}");
        }
    }

    #[test]
    fn refuses_calls_that_act_on_the_page_and_annotates_replies() {
        let idp = Some("https://accounts.google.com/v3/signin/identifier");
        for method in [
            TabMethod::Click,
            TabMethod::RightClick,
            TabMethod::TypeText,
            TabMethod::PressKey,
            TabMethod::SetValue,
            TabMethod::Select,
            TabMethod::Drag,
            TabMethod::Upload,
            TabMethod::Dialog,
            TabMethod::Evaluate,
            TabMethod::WaitForFunction,
            TabMethod::Route,
            TabMethod::ClearStorage,
        ] {
            let refusal = refusal(method, idp).expect("acting on a sign-in page is refused");
            assert_eq!(refusal["error"]["code"], "auth_wall", "{method:?}");
            assert_eq!(refusal["error"]["nothingSent"], true);
            assert_eq!(refusal["error"]["needsHuman"], true);
            assert!(
                needs_current_page(method, None),
                "{method:?} checks the current page first"
            );
        }
        for method in [
            TabMethod::Observe,
            TabMethod::Screenshot,
            TabMethod::Status,
            TabMethod::Navigate,
            TabMethod::Back,
            TabMethod::Close,
            TabMethod::WaitFor,
            TabMethod::Hover,
            TabMethod::ReadPage,
        ] {
            assert_eq!(refusal(method, idp), None, "{method:?} stays allowed");
            assert!(
                !needs_current_page(method, idp),
                "{method:?} needs no status first"
            );
        }
        assert!(needs_current_page(
            TabMethod::Observe,
            Some("https://vault.bitwarden.com/")
        ));
        assert_eq!(
            refusal(TabMethod::Click, Some("https://example.com/")),
            None
        );
        assert_eq!(refusal(TabMethod::Click, None), None);
        assert_eq!(
            refusal(
                TabMethod::Click,
                Some("https://checkout.stripe.com/c/pay/x")
            )
            .unwrap()["error"]["code"],
            "read_only_origin"
        );

        let mut reply =
            json!({"url": "https://challenges.cloudflare.com/cdn-cgi/challenge-platform/h/b"});
        annotate(TabMethod::Observe, &mut reply);
        assert_eq!(reply["authWall"]["kind"], "bot_challenge");
        assert_eq!(reply["authWall"]["needsHuman"], true);
        let mut fetched = json!({"url": "https://accounts.google.com/"});
        annotate(TabMethod::Fetch, &mut fetched);
        assert!(
            fetched.get("authWall").is_none(),
            "a fetch reply names the resource, not the tab"
        );
        let mut plain = json!({"url": "https://example.com/"});
        annotate(TabMethod::Observe, &mut plain);
        assert!(plain.get("authWall").is_none());
    }
}
