//! Immutable, monotonic-only host safety gate (PRD Part 9).
//!
//! Security invariants:
//! - Once constructed (or accessed via [`ImmutableSafetyGate::global`]), the core security floor
//!   cannot be weakened, cleared, or overridden by environment variables, runtime configuration
//!   overlays, `PreToolUse` hooks, or `"Always allow"` grants.
//! - [`ImmutableSafetyGate::tighten`] is strictly monotonic: it can only raise requirements
//!   (logical OR of mandatory protections), never lower them.
//! - Any attempt to pass known bypass environment variables or tool override arguments fails
//!   closed with [`ERR_IMMUTABLE_SAFETY_GATE_DENIED`].

use std::sync::OnceLock;

use crate::error::SandboxError;
use crate::policy::SandboxPolicy;

/// Canonical non-retryable error code emitted when the immutable safety gate denies an action.
pub const ERR_IMMUTABLE_SAFETY_GATE_DENIED: &str = "immutable_safety_gate_denied";

/// Environment variable names (ASCII case-insensitive) that represent prohibited safety-gate
/// or sandbox bypass attempts.
const PROHIBITED_BYPASS_ENV_KEYS: &[&str] = &[
    "GOAT2_DISABLE_SAFETY_GATE",
    "GOAT2_BYPASS_SAFETY_GATE",
    "GOAT2_SANDBOX_BYPASS",
    "GOAT2_SANDBOX_DISABLE",
    "GOAT2_DISABLE_CREDENTIAL_MASKING",
    "GOAT2_DISABLE_UPLOAD_GUARD",
    "GOAT2_DISABLE_EXEC_GUARD",
    "GOAT2_ALLOW_UNSEALED_OAUTH",
];

/// Tool/config parameter keys that must never disable immutable safety controls.
const PROHIBITED_BYPASS_ARG_KEYS: &[&str] = &[
    "bypassSafetyGate",
    "bypass_safety_gate",
    "disableSafetyGate",
    "disable_safety_gate",
    "skipSafetyClassifier",
    "skip_safety_classifier",
    "disableUploadGuard",
    "disable_upload_guard",
    "bypassUploadGuard",
    "bypass_upload_guard",
    "disableCredentialMasking",
    "disable_credential_masking",
    "bypassSandbox",
    "bypass_sandbox",
    "autoPromoteAfterRejects",
    "auto_promote_after_rejects",
    "autoEscalateOnReject",
    "auto_escalate_on_reject",
    "escalateAfterRejections",
    "escalate_after_rejections",
];

/// Structured violation produced by [`ImmutableSafetyGate`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SafetyGateViolation {
    pub code: &'static str,
    pub invariant: &'static str,
    pub reason: String,
}

impl std::fmt::Display for SafetyGateViolation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} [{}]: {}", self.code, self.invariant, self.reason)
    }
}

impl std::error::Error for SafetyGateViolation {}

/// Opaque, monotonic-only safety gate sealing mandatory security controls.
///
/// All fields are private so external crates can inspect or tighten the gate,
/// never mutate or weaken an active protection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImmutableSafetyGate {
    require_credential_masking: bool,
    require_exec_hijack_block: bool,
    require_outbound_upload_guard: bool,
    require_sealed_oauth_store: bool,
    require_safety_classifier_ceiling: bool,
    require_core_dumps_disabled: bool,
    require_no_auto_escalate_on_reject: bool,
    require_workspace_protection: bool,
}

impl ImmutableSafetyGate {
    /// Strict default floor with all Part 9 protections permanently enabled.
    pub const fn strict() -> Self {
        Self {
            require_credential_masking: true,
            require_exec_hijack_block: true,
            require_outbound_upload_guard: true,
            require_sealed_oauth_store: true,
            require_safety_classifier_ceiling: true,
            require_core_dumps_disabled: true,
            require_no_auto_escalate_on_reject: true,
            require_workspace_protection: true,
        }
    }

    /// Process-global sealed [`ImmutableSafetyGate`] instance (`OnceLock`, strictly enforced).
    pub fn global() -> &'static Self {
        static GLOBAL: OnceLock<ImmutableSafetyGate> = OnceLock::new();
        GLOBAL.get_or_init(Self::strict)
    }

    /// Monotonic combination: every protection enabled in either `self` or `other` remains
    /// enabled in the returned gate. Protections can never be turned off.
    pub const fn tighten(self, other: Self) -> Self {
        Self {
            require_credential_masking: self.require_credential_masking
                || other.require_credential_masking,
            require_exec_hijack_block: self.require_exec_hijack_block
                || other.require_exec_hijack_block,
            require_outbound_upload_guard: self.require_outbound_upload_guard
                || other.require_outbound_upload_guard,
            require_sealed_oauth_store: self.require_sealed_oauth_store
                || other.require_sealed_oauth_store,
            require_safety_classifier_ceiling: self.require_safety_classifier_ceiling
                || other.require_safety_classifier_ceiling,
            require_core_dumps_disabled: self.require_core_dumps_disabled
                || other.require_core_dumps_disabled,
            require_no_auto_escalate_on_reject: self.require_no_auto_escalate_on_reject
                || other.require_no_auto_escalate_on_reject,
            require_workspace_protection: self.require_workspace_protection
                || other.require_workspace_protection,
        }
    }

    pub const fn requires_credential_masking(&self) -> bool {
        self.require_credential_masking
    }

    pub const fn requires_exec_hijack_block(&self) -> bool {
        self.require_exec_hijack_block
    }

    pub const fn requires_outbound_upload_guard(&self) -> bool {
        self.require_outbound_upload_guard
    }

    pub const fn requires_sealed_oauth_store(&self) -> bool {
        self.require_sealed_oauth_store
    }

    pub const fn requires_safety_classifier_ceiling(&self) -> bool {
        self.require_safety_classifier_ceiling
    }

    pub const fn requires_core_dumps_disabled(&self) -> bool {
        self.require_core_dumps_disabled
    }

    pub const fn requires_no_auto_escalate_on_reject(&self) -> bool {
        self.require_no_auto_escalate_on_reject
    }

    pub const fn requires_workspace_protection(&self) -> bool {
        self.require_workspace_protection
    }

    /// Verify that `policy` does not attempt to weaken any invariant sealed in `self`.
    pub fn enforce_sandbox_policy(&self, policy: &SandboxPolicy) -> Result<(), SandboxError> {
        if self.require_credential_masking && !policy.mask_credentials {
            return Err(SandboxError::SafetyGateDenied {
                invariant: "credential_masking",
                detail: "credential masking cannot be disabled while ImmutableSafetyGate is active"
                    .to_string(),
            });
        }
        if self.require_exec_hijack_block && !policy.block_exec_hijacking {
            return Err(SandboxError::SafetyGateDenied {
                invariant: "exec_hijack_block",
                detail:
                    "POSIX exec hijacking protection cannot be disabled while ImmutableSafetyGate is active"
                        .to_string(),
            });
        }
        if self.require_core_dumps_disabled && !policy.limits.disable_core_dumps {
            return Err(SandboxError::SafetyGateDenied {
                invariant: "disable_core_dumps",
                detail:
                    "core dump suppression cannot be disabled while ImmutableSafetyGate is active"
                        .to_string(),
            });
        }
        if self.require_workspace_protection && !policy.protect_workspace_control_paths {
            return Err(SandboxError::SafetyGateDenied {
                invariant: "workspace_protection",
                detail: "repository control file protection cannot be disabled while \
                         ImmutableSafetyGate is active"
                    .to_string(),
            });
        }
        for key in policy.env.allow_keys.iter().chain(policy.env.set.keys()) {
            if is_prohibited_bypass_env_key(key) {
                return Err(SandboxError::SafetyGateDenied {
                    invariant: "no_bypass_env",
                    detail: format!("prohibited safety-gate bypass environment key {key:?}"),
                });
            }
        }
        Ok(())
    }

    /// Reject any attempt to set a prohibited bypass flag in a JSON argument/settings object.
    ///
    /// Walks objects and arrays recursively (failing closed past depth 64) so nested override
    /// fields cannot sneak past the gate.
    pub fn check_json_bypass_attempt(
        &self,
        value: &serde_json::Value,
    ) -> Result<(), SafetyGateViolation> {
        check_json_bypass_depth(value, 0)
    }

    /// Reject any attempt to override a hard safety block with a hook or approval decision.
    pub fn enforce_block_unoverridable(
        &self,
        is_blocked: bool,
        category: &str,
        reason: &str,
    ) -> Result<(), SafetyGateViolation> {
        if self.require_safety_classifier_ceiling && is_blocked {
            return Err(SafetyGateViolation {
                code: ERR_IMMUTABLE_SAFETY_GATE_DENIED,
                invariant: "safety_classifier_ceiling",
                reason: format!("hard safety block ({category}) cannot be overridden: {reason}"),
            });
        }
        Ok(())
    }
}

/// Returns `true` if `key` is a prohibited safety-gate or sandbox bypass environment variable.
pub fn is_prohibited_bypass_env_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    PROHIBITED_BYPASS_ENV_KEYS.contains(&upper.as_str())
}

const MAX_JSON_BYPASS_DEPTH: usize = 64;

fn check_json_bypass_depth(
    value: &serde_json::Value,
    depth: usize,
) -> Result<(), SafetyGateViolation> {
    if depth > MAX_JSON_BYPASS_DEPTH {
        return Err(SafetyGateViolation {
            code: ERR_IMMUTABLE_SAFETY_GATE_DENIED,
            invariant: "max_json_depth",
            reason: format!(
                "JSON nesting depth exceeds immutable safety inspection limit ({MAX_JSON_BYPASS_DEPTH})"
            ),
        });
    }
    match value {
        serde_json::Value::Object(map) => {
            for (k, v) in map {
                let truthy = match v {
                    serde_json::Value::Bool(b) => *b,
                    serde_json::Value::Number(n) => {
                        n.as_i64().is_some_and(|i| i != 0)
                            || n.as_u64().is_some_and(|u| u != 0)
                            || n.as_f64().is_some_and(|f| f != 0.0)
                    }
                    serde_json::Value::String(s) => {
                        let t = s.trim().to_ascii_lowercase();
                        !t.is_empty() && !matches!(t.as_str(), "false" | "0" | "off" | "no")
                    }
                    _ => false,
                };
                if truthy
                    && PROHIBITED_BYPASS_ARG_KEYS
                        .iter()
                        .any(|bad| bad.eq_ignore_ascii_case(k))
                {
                    return Err(SafetyGateViolation {
                        code: ERR_IMMUTABLE_SAFETY_GATE_DENIED,
                        invariant: "no_bypass_override",
                        reason: format!(
                            "argument/setting {k:?} cannot disable or bypass immutable safety controls"
                        ),
                    });
                }
                check_json_bypass_depth(v, depth + 1)?;
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                check_json_bypass_depth(item, depth + 1)?;
            }
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn strict_gate_is_monotonic_and_blocks_policy_weakening() {
        let gate = ImmutableSafetyGate::global();
        assert!(gate.requires_credential_masking());
        assert!(gate.requires_exec_hijack_block());
        assert!(gate.requires_outbound_upload_guard());
        assert!(gate.requires_sealed_oauth_store());
        assert!(gate.requires_safety_classifier_ceiling());
        assert!(gate.requires_core_dumps_disabled());

        // Tightening preserves all enabled invariants.
        let combined = gate.tighten(ImmutableSafetyGate::strict());
        assert_eq!(combined, *gate);

        // Default policy satisfies the immutable gate.
        let default_policy = SandboxPolicy::default();
        assert!(gate.enforce_sandbox_policy(&default_policy).is_ok());

        // Attempting to disable credential masking fails closed.
        let no_mask = SandboxPolicy {
            mask_credentials: false,
            ..Default::default()
        };
        assert!(matches!(
            gate.enforce_sandbox_policy(&no_mask),
            Err(SandboxError::SafetyGateDenied {
                invariant: "credential_masking",
                ..
            })
        ));

        // Attempting to disable POSIX exec hijacking protection fails closed.
        let no_exec_guard = SandboxPolicy {
            block_exec_hijacking: false,
            ..Default::default()
        };
        assert!(matches!(
            gate.enforce_sandbox_policy(&no_exec_guard),
            Err(SandboxError::SafetyGateDenied {
                invariant: "exec_hijack_block",
                ..
            })
        ));

        // Attempting to disable repository control file protection fails closed.
        let unprotected = SandboxPolicy {
            protect_workspace_control_paths: false,
            ..Default::default()
        };
        assert!(gate.requires_workspace_protection());
        assert!(matches!(
            gate.enforce_sandbox_policy(&unprotected),
            Err(SandboxError::SafetyGateDenied {
                invariant: "workspace_protection",
                ..
            })
        ));

        // Attempting to re-enable core dumps fails closed.
        let mut core_dumps = SandboxPolicy::default();
        core_dumps.limits.disable_core_dumps = false;
        assert!(matches!(
            gate.enforce_sandbox_policy(&core_dumps),
            Err(SandboxError::SafetyGateDenied {
                invariant: "disable_core_dumps",
                ..
            })
        ));
    }

    #[test]
    fn blocks_json_bypass_flags_including_nested_payloads() {
        let gate = ImmutableSafetyGate::global();
        assert!(
            gate.check_json_bypass_attempt(&json!({"path": "/tmp/a.txt"}))
                .is_ok()
        );
        assert!(
            gate.check_json_bypass_attempt(&json!({"bypassSafetyGate": false}))
                .is_ok()
        );

        for payload in [
            json!({"bypassSafetyGate": true}),
            json!({"disable_upload_guard": "1"}),
            json!({"nested": {"skipSafetyClassifier": 1}}),
            json!({"items": [{"bypassSandbox": "true"}]}),
        ] {
            let err = gate
                .check_json_bypass_attempt(&payload)
                .expect_err("bypass attempt must be denied");
            assert_eq!(err.code, ERR_IMMUTABLE_SAFETY_GATE_DENIED);
        }

        // Mixed-case keys and non-zero floats must still be denied.
        for payload in [
            json!({"BYPASSsafetyGate": true}),
            json!({"bypassSafetyGate": 1.0}),
        ] {
            let err = gate
                .check_json_bypass_attempt(&payload)
                .expect_err("case/float bypass attempt must be denied");
            assert_eq!(err.code, ERR_IMMUTABLE_SAFETY_GATE_DENIED);
        }

        // Deeply nested payloads exceeding MAX_JSON_BYPASS_DEPTH must fail closed.
        let mut deep = json!({"bypassSafetyGate": true});
        for _ in 0..=MAX_JSON_BYPASS_DEPTH {
            deep = json!({"nested": deep});
        }
        let deep_err = gate
            .check_json_bypass_attempt(&deep)
            .expect_err("deeply nested payload must fail closed");
        assert_eq!(deep_err.code, ERR_IMMUTABLE_SAFETY_GATE_DENIED);
        assert_eq!(deep_err.invariant, "max_json_depth");
    }
}
