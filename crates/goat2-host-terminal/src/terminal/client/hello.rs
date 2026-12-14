//! Generation negotiation and optional framed terminal features.
use super::HcError;
use serde_json::Value;

/// The protocol generation this client speaks.
pub const PROTOCOL_GENERATION: u64 = 1;

/// Result of comparing a running `herdr-core` (`hc`) daemon's `hello` `version` against
/// [super::super::HC_PINNED_VERSION].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum HcVersionStatus {
    /// Running `hc` matches the pinned version.
    Matched { version: String },
    /// Running `hc` differs from the pinned version; active PTY sessions are preserved and a
    /// clean daemon restart is recommended once active sessions finish.
    Stale { running: String, expected: String },
    /// `hello` omitted or returned an empty `version` string.
    Unknown { expected: String },
}

impl HcVersionStatus {
    pub fn is_stale(&self) -> bool {
        matches!(self, Self::Stale { .. })
    }

    /// The running `hc` is an older release than `expected` (numeric `major.minor.patch`, an
    /// optional `v` prefix and pre-release or build suffix ignored). A newer, equal or unparsable
    /// version is not older.
    pub fn is_older(&self) -> bool {
        match self {
            Self::Stale { running, expected } => {
                matches!((release_triple(running), release_triple(expected)), (Some(r), Some(e)) if r < e)
            }
            Self::Matched { .. } | Self::Unknown { .. } => false,
        }
    }

    /// The running `hc` is this release or an older one (numeric, as [Self::is_older]); a newer
    /// or unparsable version, or none, is not.
    pub fn is_not_newer(&self) -> bool {
        match self {
            Self::Matched { .. } => true,
            Self::Stale { running, expected } => {
                matches!((release_triple(running), release_triple(expected)), (Some(r), Some(e)) if r <= e)
            }
            Self::Unknown { .. } => false,
        }
    }

    pub fn running_version(&self) -> Option<&str> {
        match self {
            Self::Matched { version } => Some(version.as_str()),
            Self::Stale { running, .. } => Some(running.as_str()),
            Self::Unknown { .. } => None,
        }
    }

    pub fn warning_message(&self) -> Option<String> {
        match self {
            Self::Matched { .. } => None,
            Self::Stale { running, expected } => Some(format!(
                "running herdr-core (hc) version {running} differs from pinned {expected}; active terminal sessions are preserved — restart hc once active sessions finish"
            )),
            Self::Unknown { expected } => Some(format!(
                "running herdr-core (hc) did not report a version in hello (expected pinned {expected})"
            )),
        }
    }
}

/// Extracts a trimmed, non-empty `version` string from a `hello` JSON-RPC result object.
pub fn parse_hello_version(hello: &Value) -> Option<String> {
    hello
        .get("version")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
}

fn normalize_semver_prefix(version: &str) -> &str {
    match version.strip_prefix('v') {
        Some(rest) if rest.as_bytes().first().is_some_and(u8::is_ascii_digit) => rest,
        _ => version,
    }
}

/// `0.1.22`, `v0.1.22` or `0.1.22-rc.1+abc` as `(0, 1, 22)`; None when it is not three numbers.
fn release_triple(version: &str) -> Option<(u64, u64, u64)> {
    let core = normalize_semver_prefix(version.trim());
    let core = core.split(['-', '+']).next().unwrap_or(core);
    let mut parts = core.split('.').map(|part| part.parse::<u64>().ok());
    let triple = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(triple)
}

/// Evaluates a `hello` `version` string against `expected` (normally [super::super::HC_PINNED_VERSION]).
pub fn evaluate_hc_version(running: Option<&str>, expected: &str) -> HcVersionStatus {
    let Some(running) = running.map(str::trim).filter(|v| !v.is_empty()) else {
        return HcVersionStatus::Unknown {
            expected: expected.to_owned(),
        };
    };
    if normalize_semver_prefix(running) == normalize_semver_prefix(expected.trim()) {
        HcVersionStatus::Matched {
            version: running.to_owned(),
        }
    } else {
        HcVersionStatus::Stale {
            running: running.to_owned(),
            expected: expected.to_owned(),
        }
    }
}

#[derive(Debug, Default)]
pub struct Features {
    pub size_control: bool,
    pub automatic_input: bool,
    missing: Vec<&'static str>,
}

impl Features {
    pub(super) fn require(&self, method: &str) -> Result<(), HcError> {
        if self.missing.contains(&method) {
            return Err(HcError::Protocol(format!(
                "incompatible hc: missing required method {method}. Upgrade the running hc daemon"
            )));
        }
        Ok(())
    }

    pub(super) fn negotiate(result: &Value) -> Result<Self, HcError> {
        if result["framed"] != true || result["generation"].as_u64() != Some(PROTOCOL_GENERATION) {
            return Err(HcError::Protocol(format!(
                "incompatible hc: require framed generation {PROTOCOL_GENERATION}, received {:?}. Check the running hc version",
                result["generation"].as_u64()
            )));
        }
        // Never stop adoption of a framed older core for an unrelated missing
        // operation. Absent or empty inventories mean "unknown" on legacy hc.
        let mut missing = Vec::new();
        if let Some(methods) = result.get("methods") {
            let methods = methods
                .as_array()
                .ok_or_else(|| HcError::Protocol("invalid hc hello.methods".into()))?;
            for required in [
                "events.subscribe",
                "terminal.list",
                "terminal.get",
                "terminal.run",
                "terminal.attach",
                "terminal.kill",
                "terminal.rm",
            ] {
                if !methods.is_empty() && !methods.iter().any(|m| m == required) {
                    missing.push(required);
                }
            }
        }
        let advertised = |name: &str| {
            result["features"]
                .as_array()
                .is_some_and(|items| items.iter().any(|item| item == name))
        };
        Ok(Self {
            missing,
            size_control: advertised("size_control"),
            automatic_input: advertised("automatic_input"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn generation_methods_and_optional_features() {
        let mut reply = json!({"framed":true,"generation":0});
        assert!(
            Features::negotiate(&reply)
                .unwrap_err()
                .to_string()
                .contains("generation 1")
        );
        reply["generation"] = json!(1);
        assert!(!Features::negotiate(&reply).unwrap().size_control);
        reply["features"] = json!(["automatic_input", "future"]);
        let features = Features::negotiate(&reply).unwrap();
        assert!(features.automatic_input && !features.size_control);
        reply["methods"] = json!([
            "events.subscribe",
            "terminal.list",
            "terminal.get",
            "terminal.run"
        ]);
        assert!(
            Features::negotiate(&reply)
                .unwrap()
                .require("terminal.attach")
                .unwrap_err()
                .to_string()
                .contains("terminal.attach")
        );
    }
}
