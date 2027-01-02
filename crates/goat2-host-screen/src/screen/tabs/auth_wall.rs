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
//!
//! A challenge inside an ordinary page has no address of its own. The browser looks for one with
//! page-scripts/challenge_probe.js, names it in an observation (`challenge`), and refuses a call that could act on the page
//! while it shows (`bot_challenge`). Both read here like a challenge page.

use super::*;
use crate::direct_cdp::webauthn::{
    WEBAUTHN_REQUIRED_CODE, WebAuthnCeremonySignal, canonical_http_origin,
};
use crate::secrets::{BlockedActionKind, BlockedHostCategory, HostAccessDecision, evaluate_url};
use url::{Host, Url};

/// Warning attached to browser CAPTCHA / bot-challenge handoffs so agents stop retrying and avoid
/// triggering challenge cascades across other devices sharing the same LAN or public IP.
pub const BOT_CHALLENGE_LAN_CASCADE_WARNING: &str = "Warning: repeated automated retries before a person solves a CAPTCHA can trigger challenge cascades on other devices sharing this LAN or public IP. Stop retrying and ask the person to complete the challenge in this tab.";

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
                "Ask the person to complete the challenge in this tab, then observe it again. Never try to solve or get around it. Avoid automated retries, which can trigger CAPTCHA cascades on other devices sharing this LAN or public IP."
            }
            Self::Payment => {
                "Ask the person to complete the payment step in this tab, then observe it again."
            }
        }
    }

    fn warning(self) -> Option<&'static str> {
        match self {
            Self::BotChallenge => Some(BOT_CHALLENGE_LAN_CASCADE_WARNING),
            Self::SignIn | Self::Payment => None,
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

/// Modal status withholds the page URL. The browser can still apply the same rules locally.
pub(crate) fn dialog_page_refusal(url: &str) -> Option<&'static str> {
    if super::agent_url::is_tier_a(url) {
        return Some("restricted_url");
    }
    classify(url).map(HumanOnlyPage::code)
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

/// A page whose address is the challenge itself. One that a site shows at its own address is the browser's to find.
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
    use TabMethod::*;
    match method {
        Open | Navigate | Back | Forward | Reload | Close => true,
        Observe | Logs | ListTabs | SelectTab | Claim | ClaimExternalTab | Keep => true,
        Status | ReadPage | Fetch | Screenshot | Hover | Scroll | SelectText => true,
        VerifyState | WaitFor | DomSettle | ReadSiteNote | WriteSiteNote => true,
        Emulate | Network | WsFrames | Analyze | Pdf | ExportHar | Unroute => true,
        // Vault fills have their own live-origin check.
        FillSecret | FillLogin | FillCard | FillOneTimeCode => true,
        Click | RightClick | TypeText | Paste | PressKey | SetValue => false,
        Select | Drag | Upload | Dialog | Evaluate | WaitForFunction => false,
        Route | ClearStorage | Batch => false,
    }
}

/// Calls that press nothing but still reach the page, or change how it sees the browser. A challenge watches for both.
fn reaches_the_page(method: TabMethod) -> bool {
    use TabMethod::{Emulate, Hover, Scroll, SelectText};
    matches!(method, Hover | Scroll | SelectText | Emulate)
}

/// Calls after which the page may have moved without the desktop saying where (its replies carry no URL).
pub(super) fn may_navigate(method: TabMethod) -> bool {
    use TabMethod::*;
    matches!(
        method,
        Navigate
            | Back
            | Forward
            | Reload
            | Click
            | RightClick
            | TypeText
            | Paste
            | PressKey
            | SetValue
            | Drag
            | Select
            | Upload
            | Dialog
            | Evaluate
            | WaitForFunction
    )
}

/// Whether this call must know the tab's current page before it goes out: it could act on the page, or the tab was
/// last seen on a tier A page.
pub(super) fn needs_current_page(method: TabMethod, last_url: Option<&str>) -> bool {
    challenge_blocks(method) || last_url.is_some_and(super::agent_url::is_tier_a)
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

pub(super) fn challenge_blocks(method: TabMethod) -> bool {
    !reads_or_leaves(method) || reaches_the_page(method)
}

pub(super) fn guard(method: TabMethod, url: Option<&str>, tab: &ScreenTabRef) -> Option<Value> {
    if challenge_blocks(method)
        && super::super::handoff_lease::hold(
            tab,
            url.and_then(classify) == Some(HumanOnlyPage::BotChallenge),
        )
    {
        return Some(challenge_refusal());
    }
    refusal(method, url)
}

/// The refusal for a call that could act on a tab whose page is person-only, or None.
pub(super) fn refusal(method: TabMethod, page_url: Option<&str>) -> Option<Value> {
    let page = classify(page_url?)?;
    let refused = !reads_or_leaves(method)
        || (page == HumanOnlyPage::BotChallenge && reaches_the_page(method));
    refused.then(|| refused_page(page))
}

/// The refusal while the page shows a challenge, whatever its address. The browser looked right before it would have acted.
pub(super) fn challenge_refusal() -> Value {
    refused_page(HumanOnlyPage::BotChallenge)
}

const WEBAUTHN_MESSAGE: &str =
    "This page triggered a WebAuthn passkey ceremony; only the person can complete it.";
const WEBAUTHN_NEXT_STEP: &str = "Ask the person to complete the passkey or WebAuthn prompt in this tab, then observe it again. Never attempt to bypass or automate WebAuthn prompts.";

/// Structured `needsHuman` refusal emitted when a managed/headless tab triggers a WebAuthn
/// assertion or registration ceremony, carrying canonical origin metadata and zero credentials.
pub(super) fn webauthn_refusal(
    signal: Option<&WebAuthnCeremonySignal>,
    fallback_url: Option<&str>,
) -> Value {
    let mut detail = serde_json::Map::new();
    detail.insert("kind".into(), json!(WEBAUTHN_REQUIRED_CODE));
    if let Some(sig) = signal {
        detail.insert("operation".into(), json!(sig.operation.as_str()));
        detail.insert("origin".into(), json!(sig.origin));
        if let Some(rp_id) = &sig.rp_id {
            detail.insert("rpId".into(), json!(rp_id));
        }
    } else if let Some(origin) = fallback_url.and_then(canonical_http_origin) {
        detail.insert("origin".into(), json!(origin));
    }
    json!({
        "error": {
            "code": WEBAUTHN_REQUIRED_CODE,
            "message": format!("{WEBAUTHN_MESSAGE} Nothing was sent."),
            "nextStep": WEBAUTHN_NEXT_STEP,
            "effectStarted": false,
            "nothingSent": true,
            "needsHuman": true,
            "detail": Value::Object(detail),
        }
    })
}

fn refused_page(page: HumanOnlyPage) -> Value {
    let mut error = json!({
        "code": page.code(),
        "message": format!("{} Nothing was sent.", page.message()),
        "nextStep": page.next_step(),
        "effectStarted": false,
        "nothingSent": true,
        "needsHuman": true
    });
    if let (Some(warning), Some(obj)) = (page.warning(), error.as_object_mut()) {
        obj.insert("warning".to_owned(), Value::String(warning.to_owned()));
    }
    json!({ "error": error })
}

/// Adds an `authWall` note to a reply whose tab page is person-only (a fetch reply names the fetched resource, not
/// the tab's page, so it gets none).
pub(super) fn annotate(method: TabMethod, value: &mut Value) {
    if method == TabMethod::Fetch {
        return;
    }
    let shown = value
        .as_object_mut()
        .and_then(|v| v.remove("challenge"))
        .filter(|v| v["vendor"].is_string());
    let raw_webauthn = value.as_object_mut().and_then(|v| v.remove("webauthn"));
    let page_url = verified_url_of(value).map(str::to_owned);
    let webauthn = raw_webauthn
        .as_ref()
        .and_then(|raw| WebAuthnCeremonySignal::from_json(raw, page_url.as_deref()));
    let by_address = page_url.as_deref().and_then(classify);

    if let Some(signal) = webauthn
        && !matches!(
            by_address,
            Some(HumanOnlyPage::BotChallenge | HumanOnlyPage::Payment)
        )
        && shown.is_none()
    {
        if let Some(obj) = value.as_object_mut() {
            let mut wall = json!({
                "kind": WEBAUTHN_REQUIRED_CODE,
                "needsHuman": true,
                "message": WEBAUTHN_MESSAGE,
                "nextStep": WEBAUTHN_NEXT_STEP,
                "operation": signal.operation.as_str(),
                "origin": signal.origin,
            });
            if let (Some(rp_id), Some(wall_obj)) = (&signal.rp_id, wall.as_object_mut()) {
                wall_obj.insert("rpId".to_owned(), Value::String(rp_id.clone()));
            }
            obj.insert("authWall".to_owned(), wall);
        }
        return;
    }

    let Some(page) = by_address.or(shown.map(|_| HumanOnlyPage::BotChallenge)) else {
        return;
    };
    if let Some(obj) = value.as_object_mut() {
        let mut wall = json!({
            "kind": page.kind(),
            "needsHuman": true,
            "message": page.message(),
            "nextStep": page.next_step()
        });
        if let (Some(warning), Some(wall_obj)) = (page.warning(), wall.as_object_mut()) {
            wall_obj.insert("warning".to_owned(), Value::String(warning.to_owned()));
        }
        obj.insert("authWall".to_owned(), wall);
    }
}

#[cfg(test)]
#[path = "auth_wall_tests.rs"]
mod tests;
