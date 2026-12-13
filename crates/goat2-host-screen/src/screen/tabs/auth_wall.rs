//! PRD Part 4-2 2.2/2.3: pages only the person acts on.
//!
//! The immutable identity-provider and payment rules (goat2_host_secrets::blocked_hosts, already enforced on secret
//! fills and passkeys) plus federated sign-in requests and bot-challenge addresses mark a page as the person's:
//! - an identity-provider sign-in or consent page, an OAuth/OIDC authorization request or a SAML exchange on any host
//!   (origin tier B), and a CAPTCHA or bot challenge, are an auth wall (`auth_wall`);
//! - a payment or checkout page is read-only (origin tier C, `read_only_origin`).
//!
//! On such a page the tab dispatcher refuses an agent's input (click, typing, keys, set value, select, drag, upload)
//! before anything reaches the browser, with needsHuman; observing, reading, waiting, navigating elsewhere and closing
//! stay allowed, and the vault fills keep their own live-origin check (secret_fill.rs). A reply whose page is such a
//! page carries an `authWall` note so the agent hands off at once instead of guessing.
//!
//! The check reads the page the browser last reported for the tab: every navigation, observe and status reply
//! updates it, so after the person finishes, one observe lets the agent go on. A person's own control of the tab is
//! untouched.

use super::*;
use crate::secrets::{BlockedActionKind, BlockedHostCategory, HostAccessDecision, evaluate_url};
use url::Url;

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

/// The kind of person-only page at this URL, or None.
pub(super) fn classify(url: &str) -> Option<HumanOnlyPage> {
    let parsed = Url::parse(url).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    if is_bot_challenge(&parsed) {
        return Some(HumanOnlyPage::BotChallenge);
    }
    match evaluate_url(url, BlockedActionKind::BrowserAutomation) {
        HostAccessDecision::Blocked(signal) => match signal.category {
            BlockedHostCategory::IdentityProvider => Some(HumanOnlyPage::SignIn),
            BlockedHostCategory::PaymentCheckout => Some(HumanOnlyPage::Payment),
            BlockedHostCategory::MalformedTarget => None,
        },
        HostAccessDecision::Allowed => {
            is_federated_sign_in(&parsed).then_some(HumanOnlyPage::SignIn)
        }
    }
}

/// An OAuth 2.0 / OIDC authorization request, a SAML exchange or an AD FS sign-in, on any host.
fn is_federated_sign_in(url: &Url) -> bool {
    let has = |key: &str| url.query_pairs().any(|(k, _)| k.eq_ignore_ascii_case(key));
    (has("response_type") && has("client_id"))
        || has("SAMLRequest")
        || has("SAMLResponse")
        || url.path().to_ascii_lowercase().starts_with("/adfs/ls")
}

fn is_bot_challenge(url: &Url) -> bool {
    let host = url
        .host_str()
        .unwrap_or("")
        .trim_end_matches('.')
        .to_ascii_lowercase();
    let under = |domain: &str| host == domain || host.ends_with(&format!(".{domain}"));
    let path = url.path();
    under("challenges.cloudflare.com")
        || path.starts_with("/cdn-cgi/challenge-platform/")
        || url.query_pairs().any(|(k, _)| k.starts_with("__cf_chl_"))
        || (under("google.com") && (path.starts_with("/sorry/") || path.starts_with("/recaptcha/")))
        || (under("recaptcha.net") && path.starts_with("/recaptcha/"))
        || under("hcaptcha.com")
        || under("captcha-delivery.com")
        || under("arkoselabs.com")
        || under("funcaptcha.com")
}

/// Input on the page itself: what an agent must leave to the person on a person-only page.
fn is_page_input(method: TabMethod) -> bool {
    matches!(
        method,
        TabMethod::Click
            | TabMethod::RightClick
            | TabMethod::TypeText
            | TabMethod::PressKey
            | TabMethod::SetValue
            | TabMethod::Select
            | TabMethod::Drag
            | TabMethod::Upload
    )
}

/// The refusal for page input on a tab whose last reported page is person-only, or None.
pub(super) fn refusal(method: TabMethod, page_url: Option<&str>) -> Option<Value> {
    if !is_page_input(method) {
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

/// Adds an `authWall` note to a reply whose page is person-only.
pub(super) fn annotate(value: &mut Value) {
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
                "https://shop.example.com/?__cf_chl_rt_tk=abc",
                Some(BotChallenge),
            ),
            (
                "https://shop.example.com/cdn-cgi/challenge-platform/h/g/orchestrate",
                Some(BotChallenge),
            ),
            (
                "https://www.google.com/sorry/index?continue=x",
                Some(BotChallenge),
            ),
            ("https://www.google.com/search?q=sorry", None),
            (
                "https://newassets.hcaptcha.com/captcha/v1",
                Some(BotChallenge),
            ),
            ("https://checkout.stripe.com/c/pay/cs_test", Some(Payment)),
            ("https://www.paypal.com/checkoutnow", Some(Payment)),
            ("https://example.com/", None),
            ("http://localhost:3000/login", None),
            ("about:blank", None),
            ("not a url", None),
        ] {
            assert_eq!(classify(url), want, "{url}");
        }
    }

    #[test]
    fn refuses_page_input_only_and_annotates_replies() {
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
        ] {
            let refusal = refusal(method, idp).expect("page input on a sign-in page is refused");
            assert_eq!(refusal["error"]["code"], "auth_wall");
            assert_eq!(refusal["error"]["nothingSent"], true);
            assert_eq!(refusal["error"]["needsHuman"], true);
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
        }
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
            json!({"url": "https://shop.example.com/?__cf_chl_tk=abc", "title": "Just a moment"});
        annotate(&mut reply);
        assert_eq!(reply["authWall"]["kind"], "bot_challenge");
        assert_eq!(reply["authWall"]["needsHuman"], true);
        let mut plain = json!({"url": "https://example.com/"});
        annotate(&mut plain);
        assert!(plain.get("authWall").is_none());
    }
}
