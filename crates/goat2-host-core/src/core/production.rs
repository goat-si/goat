//! What a production host turns on that tests never do: memory model downloads (moved from
//! goat2-host server.rs) and automatic runtime and server updates (S2/S3).

use super::HostOptions;
use crate::providers::usage_ledger::DEFAULT_COLD_WARMUP_DELAY;

/// Sets the production-only options: memory model auto-download (real engine, unless
/// `GOAT2_MEMORY_AUTO_DOWNLOAD`/`GOAT2_OFFLINE` say otherwise), the usage ledger's warm-up (real
/// engine) and automatic updates (`auto_update_service`: None = no loop, the default for test hosts).
pub fn apply_production_options(
    opts: &mut HostOptions,
    real_engine: bool,
    auto_update_service: Option<bool>,
) {
    opts.memory_auto_download = memory_auto_download_from_env(real_engine);
    opts.usage_cold_warmup = real_engine.then_some(DEFAULT_COLD_WARMUP_DELAY);
    opts.auto_update_service = auto_update_service;
}

fn memory_auto_download_from_env(real_engine: bool) -> bool {
    parse_memory_auto_download(
        real_engine,
        std::env::var("GOAT2_MEMORY_AUTO_DOWNLOAD").ok().as_deref(),
        std::env::var("GOAT2_OFFLINE").ok().as_deref(),
    )
}

fn parse_memory_auto_download(
    real_engine: bool,
    explicit: Option<&str>,
    offline: Option<&str>,
) -> bool {
    if let Some(val) = explicit {
        let normalized = val.trim().to_ascii_lowercase();
        if matches!(normalized.as_str(), "0" | "false" | "off" | "no") {
            return false;
        }
        if matches!(normalized.as_str(), "1" | "true" | "on" | "yes") {
            return true;
        }
    }
    if let Some(val) = offline
        && matches!(
            val.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes"
        )
    {
        return false;
    }
    real_engine
}

#[cfg(test)]
mod tests {
    #[test]
    fn memory_auto_download_gates_on_real_engine_and_explicit_env_overrides() {
        // Default: fake/test engines never auto-download; real production hosts do.
        assert!(!super::parse_memory_auto_download(false, None, None));
        assert!(super::parse_memory_auto_download(true, None, None));
        // Offline env disables auto-download even on real production hosts.
        assert!(!super::parse_memory_auto_download(true, None, Some("1")));
        assert!(!super::parse_memory_auto_download(true, None, Some("true")));
        // Explicit GOAT2_MEMORY_AUTO_DOWNLOAD overrides defaults.
        assert!(!super::parse_memory_auto_download(true, Some("0"), None));
        assert!(!super::parse_memory_auto_download(true, Some("off"), None));
        assert!(super::parse_memory_auto_download(false, Some("1"), None));
        assert!(super::parse_memory_auto_download(
            false,
            Some("true"),
            Some("1")
        ));
    }
}
