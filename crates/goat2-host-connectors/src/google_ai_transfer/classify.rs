//! Which policy one provider sign-in gets. Explicit allow lists only: anything not named here asks
//! for confirmation, and anything that may be a Gemini key is blocked.

use goat2_contracts::GoogleAiTransferPolicy as Policy;
use goat2_contracts::google_ai_transfer_reason as reason;

/// What the host knows about Gemini API keys in one provider instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GeminiKeyUse {
    /// The host listed every credential and none is a Gemini key.
    None,
    /// A Gemini key is in use. "readable" says the host can read that exact key, "attested" that a
    /// stored paid attestation matches it.
    Present { readable: bool, attested: bool },
    /// The host could not list the credentials or their provider types.
    NotRuledOut,
}

/// The facts one classification reads.
#[derive(Debug, Clone, Copy)]
pub struct TransferSubject<'a> {
    /// Provider driver, or live-voice / media-gen for the reserved ids.
    pub driver: &'a str,
    /// The voice or media vendor for the reserved drivers (openai, xai, gemini, ...).
    pub vendor: Option<&'a str>,
    /// Sign-in kind from the instance's own settings or a finished probe.
    pub auth_kind: Option<&'a str>,
    pub plan: Option<&'a str>,
    /// Requests go to a custom endpoint, loopback included.
    pub custom_endpoint: bool,
    /// An API key from the environment or a helper overrides the named sign-in.
    pub key_override: bool,
    /// The model about to run, when known.
    pub model: Option<&'a str>,
    pub gemini_key: GeminiKeyUse,
    /// The host itself verified a local runtime. A loopback address is not enough.
    pub verified_local_runtime: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Classification {
    pub policy: Policy,
    pub reason: Option<&'static str>,
    pub can_attest_paid_gemini_key: bool,
    pub paid_gemini_key_attested: bool,
}

impl Classification {
    const fn new(policy: Policy, reason: Option<&'static str>) -> Self {
        Self {
            policy,
            reason,
            can_attest_paid_gemini_key: false,
            paid_gemini_key_attested: false,
        }
    }

    const fn blocked(reason: &'static str) -> Self {
        Self::new(Policy::FreeGeminiBlocked, Some(reason))
    }
}

pub fn classify(subject: &TransferSubject<'_>) -> Classification {
    let kind = normal(subject.auth_kind);
    let kind = kind.as_str();
    let antigravity = subject.driver == "antigravity";

    // 0. Cursor is retired. An account saved with it stays blocked, whatever key it holds.
    if subject.driver == "cursor" {
        return Classification::blocked(reason::UNVERIFIED_PROVIDER_TRAINING_POLICY);
    }

    // 1. A Gemini key anywhere in the instance.
    let key = match subject.gemini_key {
        GeminiKeyUse::None if antigravity && kind == "gemini-api-key" => GeminiKeyUse::Present {
            readable: false,
            attested: false,
        },
        other => other,
    };
    match key {
        GeminiKeyUse::Present { readable, attested } => {
            let attested = readable && attested;
            return Classification {
                can_attest_paid_gemini_key: readable,
                paid_gemini_key_attested: attested,
                ..if attested {
                    Classification::new(Policy::CommercialOrApiConfirm, None)
                } else {
                    Classification::blocked(reason::GEMINI_API_KEY_UNVERIFIED_BILLING)
                }
            };
        }
        GeminiKeyUse::NotRuledOut => {
            return Classification::blocked(reason::GEMINI_KEY_NOT_RULED_OUT);
        }
        GeminiKeyUse::None => {}
    }
    // A custom endpoint serving a Gemini model may use any Gemini key behind it.
    if subject.custom_endpoint
        && subject
            .model
            .is_some_and(|m| m.to_ascii_lowercase().contains("gemini"))
    {
        return Classification::blocked(reason::GEMINI_KEY_NOT_RULED_OUT);
    }

    // 2. Antigravity: only a named business sign-in passes. A missing kind is the personal default.
    if antigravity && !matches!(kind, "oauth-business" | "agent-platform") {
        return Classification::blocked(reason::ANTIGRAVITY_PERSONAL_TELEMETRY_UNVERIFIED);
    }

    // 3. No official terms or opt-out guide yet.
    if subject.driver == "grok" && kind != "api_key" {
        return Classification::blocked(reason::UNVERIFIED_PROVIDER_TRAINING_POLICY);
    }

    // 5. Local, only when the host verified it.
    if subject.verified_local_runtime {
        return Classification::new(Policy::LocalOnly, None);
    }

    // 6. Named API and commercial sign-ins on the provider's own endpoint.
    if !subject.custom_endpoint && commercial(subject, kind) {
        return Classification::new(Policy::CommercialOrApiConfirm, None);
    }

    // 7. Everything else.
    let known_consumer = !subject.custom_endpoint
        && !subject.key_override
        && matches!(
            (subject.driver, kind),
            ("codex", "chatgpt") | ("claudeAgent", "claude.ai" | "claude_ai" | "oauth")
        )
        && subject.plan.is_some_and(|p| !p.trim().is_empty());
    Classification::new(
        Policy::PersonalPlanConfirm,
        (!known_consumer).then_some(reason::UNKNOWN_PROVIDER_OR_PLAN),
    )
}

fn commercial(subject: &TransferSubject<'_>, kind: &str) -> bool {
    let plan = normal(subject.plan);
    let plan = plan.as_str();
    match subject.driver {
        "antigravity" => matches!(kind, "oauth-business" | "agent-platform"),
        "grok" => kind == "api_key",
        "codex" => match kind {
            "apikey" => true,
            "chatgpt" => matches!(
                plan,
                "team"
                    | "business"
                    | "self_serve_business_usage_based"
                    | "self_serve_business_prolite"
                    | "enterprise"
                    | "enterprise_cbp_usage_based"
                    | "enterprise_cbp_automation"
            ),
            _ => false,
        },
        "claudeAgent" => match kind {
            "api_key" => true,
            "claude.ai" | "claude_ai" | "oauth" => {
                !subject.key_override && matches!(plan, "team" | "enterprise")
            }
            _ => false,
        },
        "live-voice" | "media-gen" => matches!(subject.vendor, Some("openai" | "xai")),
        _ => false,
    }
}

fn normal(value: Option<&str>) -> String {
    value.map(str::trim).unwrap_or("").to_ascii_lowercase()
}
