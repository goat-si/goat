//! Pure engine routing for agent tabs (PRD part3/engines.md section 2): the order a
//! `screen.openTab()` tries engines in, the local development rule and the reason text the engine
//! pill shows. Nothing here touches a browser.
//!
//! Every text built here lands in a persisted screen cell row, so it comes from a fixed
//! vocabulary: never a URL, a page title or an engine's own error text.

use goat2_contracts::{BrowserEngine, EngineDiagnosis, EngineDiagnosisState};

/// The host switch naming the engine for agent tabs: `auto`, `aside`, `chrome`, `ego` or `builtin`.
/// Unset means [EngineSelection::Default].
pub const ENGINE_ENV: &str = "GOAT2_BROWSER_ENGINE";

/// Which engines may serve agent tabs on this host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineSelection {
    /// Nothing chosen: GOAT browser serves every tab. This stays the default until Aside serves
    /// observe, click and type; [EngineSelection::Auto] is opt-in until then.
    Default,
    /// The automatic order Aside, Chrome, Ego, GOAT browser; local development pages use GOAT browser.
    Auto,
    /// The person named one engine. It wins over the local development rule; when it is not
    /// ready the tab opens in GOAT browser and the choice says so.
    Explicit(BrowserEngine),
}

impl EngineSelection {
    /// Reads a switch value. Unset or blank is [EngineSelection::Default]; anything unknown is an
    /// error carrying the value, so the caller can log it and keep the default.
    pub fn parse(value: Option<&str>) -> Result<Self, String> {
        let Some(raw) = value.map(str::trim).filter(|v| !v.is_empty()) else {
            return Ok(Self::Default);
        };
        match raw.to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "aside" => Ok(Self::Explicit(BrowserEngine::Aside)),
            "chrome" => Ok(Self::Explicit(BrowserEngine::Chrome)),
            "ego" => Ok(Self::Explicit(BrowserEngine::Ego)),
            "builtin" => Ok(Self::Explicit(BrowserEngine::Builtin)),
            _ => Err(raw.to_owned()),
        }
    }

    /// [Self::parse] of [ENGINE_ENV]; an unknown value is logged and read as the default.
    pub fn from_env() -> Self {
        let value = std::env::var(ENGINE_ENV).ok();
        Self::parse(value.as_deref()).unwrap_or_else(|unknown| {
            tracing::warn!(
                value = %unknown,
                "unknown {ENGINE_ENV} value; GOAT browser serves agent tabs (use auto, aside, ego or builtin)"
            );
            Self::Default
        })
    }

    /// Whether any engine other than GOAT browser can serve a tab.
    pub fn uses_external_engines(&self) -> bool {
        match self {
            Self::Default => false,
            Self::Auto => true,
            Self::Explicit(engine) => *engine != BrowserEngine::Builtin,
        }
    }
}

/// Whether a page is local development work that GOAT browser serves when no engine is named:
/// `localhost` and its subdomains, loopback and unspecified addresses (`127.0.0.0/8`, `::1`,
/// `0.0.0.0`, IPv4-mapped forms of those), `*.test`, `*.local` and `file:` pages. Input without a
/// scheme (`localhost:3000`) is read as http. Unparsable URLs are not local.
pub fn is_local_dev_url(url: &str) -> bool {
    let parsed = url::Url::parse(url)
        .ok()
        .filter(|u| u.has_host() || u.scheme() == "file")
        .or_else(|| url::Url::parse(&format!("http://{url}")).ok());
    let Some(parsed) = parsed else {
        return false;
    };
    if parsed.scheme() == "file" {
        return true;
    }
    match parsed.host() {
        Some(url::Host::Domain(domain)) => is_local_dev_domain(domain),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback() || ip.is_unspecified(),
        Some(url::Host::Ipv6(ip)) => {
            ip.is_loopback()
                || ip.is_unspecified()
                || ip
                    .to_ipv4_mapped()
                    .is_some_and(|v4| v4.is_loopback() || v4.is_unspecified())
        }
        None => false,
    }
}

fn is_local_dev_domain(domain: &str) -> bool {
    let domain = domain.trim_end_matches('.').to_ascii_lowercase();
    domain == "localhost"
        || [".localhost", ".test", ".local"]
            .iter()
            .any(|suffix| domain.ends_with(suffix))
}

/// Why a plan has its order (it decides the reason text).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanWhy {
    /// [EngineSelection::Default].
    Default,
    /// [EngineSelection::Auto] for a local development page.
    LocalDevPage,
    /// [EngineSelection::Auto] for any other page.
    Automatic,
    /// [EngineSelection::Explicit]; `local_dev_page` notes that the named engine has no console or
    /// network logs for a local page.
    Requested { local_dev_page: bool },
    /// The call itself named the engine.
    Named { local_dev_page: bool },
}

/// The engines one `openTab` tries, in order. Always ends with GOAT browser, so a tab can open
/// even when every other engine is unavailable (each skip is recorded as an attempt).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnginePlan {
    pub order: Vec<BrowserEngine>,
    pub why: PlanWhy,
}

impl EnginePlan {
    /// In the automatic order a connected Chrome comes before Aside while only Aside's own CLI could serve it.
    pub fn prefer_connected(&mut self, aside: bool, chrome: bool) {
        if self.why == PlanWhy::Automatic && chrome && !aside {
            self.order
                .sort_by_key(|engine| *engine != BrowserEngine::Chrome);
        }
    }
}

/// The order for one `openTab(url)` under `selection`.
pub fn plan(selection: &EngineSelection, url: &str) -> EnginePlan {
    let builtin_only = |why| EnginePlan {
        order: vec![BrowserEngine::Builtin],
        why,
    };
    match selection {
        EngineSelection::Default => builtin_only(PlanWhy::Default),
        EngineSelection::Auto if is_local_dev_url(url) => builtin_only(PlanWhy::LocalDevPage),
        EngineSelection::Auto => EnginePlan {
            order: vec![
                BrowserEngine::Aside,
                BrowserEngine::Chrome,
                BrowserEngine::Ego,
                BrowserEngine::Builtin,
            ],
            why: PlanWhy::Automatic,
        },
        EngineSelection::Explicit(engine) => {
            let why = PlanWhy::Requested {
                local_dev_page: is_local_dev_url(url),
            };
            if *engine == BrowserEngine::Builtin {
                builtin_only(why)
            } else {
                EnginePlan {
                    order: vec![engine.clone(), BrowserEngine::Builtin],
                    why,
                }
            }
        }
    }
}

/// The name people see for an engine.
pub fn engine_name(engine: &BrowserEngine) -> &str {
    match engine {
        BrowserEngine::Aside => "Aside",
        BrowserEngine::Chrome => "Chrome",
        BrowserEngine::Ego => "Ego",
        BrowserEngine::Builtin => "GOAT browser",
        BrowserEngine::Unknown(other) => other.as_str(),
    }
}

/// An attempt's reason for an engine this host has no adapter for.
pub const NO_ADAPTER_REASON: &str = "GOAT cannot drive this engine on this host yet";

/// An attempt's reason for an engine whose readiness check did not say ready: the state in words
/// and the engine's next step.
pub fn diagnosis_reason(diagnosis: &EngineDiagnosis) -> String {
    let state = match &diagnosis.state {
        EngineDiagnosisState::Ready => "ready",
        EngineDiagnosisState::NotInstalled => "not installed",
        EngineDiagnosisState::NotRunning => "not running",
        EngineDiagnosisState::NotSignedIn => "not signed in",
        EngineDiagnosisState::Busy => "busy",
        EngineDiagnosisState::ExtensionNotConnected => "extension not connected",
        EngineDiagnosisState::ProfileSelectionRequired => "profile selection required",
        EngineDiagnosisState::VersionMismatch => "version mismatch",
        EngineDiagnosisState::Unknown(_) => "not ready",
    };
    match diagnosis.next_step.as_deref().filter(|s| !s.is_empty()) {
        Some(next) => format!("{state}: {next}"),
        None => state.to_owned(),
    }
}

/// The engine pill's reason for a tab `plan` opened in `chosen`. `previous` is the engine the
/// thread used last, so a change of engine within a thread is always spelled out.
pub fn choice_reason(
    plan: &EnginePlan,
    chosen: &BrowserEngine,
    previous: Option<&BrowserEngine>,
) -> String {
    let first = plan.order.first().unwrap_or(&BrowserEngine::Builtin);
    let mut reason = if chosen == first || matches!(plan.why, PlanWhy::Named { .. }) {
        match plan.why {
            PlanWhy::Default => format!(
                "GOAT browser serves agent tabs on this host ({ENGINE_ENV} is not set to auto)"
            ),
            PlanWhy::LocalDevPage => {
                "Local development page: GOAT browser keeps its console and network logs".to_owned()
            }
            PlanWhy::Automatic => {
                let order: Vec<&str> = plan.order.iter().map(engine_name).collect();
                format!(
                    "{} is the first ready engine in the order {}",
                    engine_name(chosen),
                    order.join(", ")
                )
            }
            PlanWhy::Requested { local_dev_page } | PlanWhy::Named { local_dev_page } => {
                let mut text = format!("{} was requested", engine_name(chosen));
                if matches!(plan.why, PlanWhy::Requested { .. }) {
                    text.push_str(&format!(" with {ENGINE_ENV}"));
                }
                if local_dev_page && *chosen != BrowserEngine::Builtin {
                    text.push_str("; console and network logs are only in GOAT browser");
                }
                text
            }
        }
    } else if matches!(plan.why, PlanWhy::Requested { .. }) {
        format!(
            "{} was requested but is not ready, so this tab opened in {} (see attempts)",
            engine_name(first),
            engine_name(chosen)
        )
    } else {
        format!(
            "No engine before {} was ready, so this tab opened there (see attempts)",
            engine_name(chosen)
        )
    };
    if let Some(previous) = previous.filter(|p| *p != chosen) {
        reason.push_str(&format!(
            "; this thread used {} before",
            engine_name(previous)
        ));
    }
    reason
}

#[cfg(test)]
#[path = "routing_tests.rs"]
mod tests;
