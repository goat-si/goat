//! What GOAT's provider list says about each runtime: where its binary is (the
//! `runtime-locations` record, [record_from]) and which runtimes automatic updates leave to the
//! Update dialog because no turned-on, signed-in provider runs them ([automatic_update_holds]).

use std::collections::BTreeMap;

use goat2_contracts::{ServerProviderAuthStatus, ServerProviderEntry};

use super::runtime_install::{
    RUNTIME_PROGRAMS, RuntimeLocations, is_absolute_record_path, runtime_for_driver,
};

/// The record for the current provider list: per runtime the binary of its default instance
/// (instance id = driver), else of the first enabled instance that found one. POSIX and Windows
/// (`C:\...`, UNC) paths are both kept (#4769).
#[must_use]
pub fn record_from(login_path: String, providers: &[ServerProviderEntry]) -> RuntimeLocations {
    let mut entries: Vec<&ServerProviderEntry> = providers
        .iter()
        .filter(|e| e.enabled && e.probe.installed)
        .collect();
    entries.sort_by_key(|e| e.instance_id.as_str() != e.driver);
    let mut binaries: Vec<(String, String)> = Vec::new();
    for entry in entries {
        let (Some(runtime), Some(path)) = (
            runtime_for_driver(&entry.driver),
            entry.probe.binary_path.as_deref(),
        ) else {
            continue;
        };
        if is_absolute_record_path(path) && !binaries.iter().any(|(r, _)| r == runtime) {
            binaries.push((runtime.to_owned(), path.to_owned()));
        }
    }
    RuntimeLocations {
        login_path,
        binaries,
    }
}

/// One provider instance as automatic updates see it: its driver, whether it is turned on, and
/// whether its probe found it signed out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderUse {
    pub driver: String,
    pub enabled: bool,
    pub signed_out: bool,
}

impl From<&ServerProviderEntry> for ProviderUse {
    fn from(entry: &ServerProviderEntry) -> Self {
        Self {
            driver: entry.driver.clone(),
            enabled: entry.enabled,
            signed_out: entry.probe.auth.status == ServerProviderAuthStatus::Unauthenticated,
        }
    }
}

/// The runtimes automatic updates skip, with why: GOAT has providers for the runtime and every one
/// of them is turned off or signed out (an unknown sign-in counts as in use). A runtime no provider
/// names (OpenCodex, a CLI found only on PATH) is never held here. The Update dialog still offers
/// a held runtime; a person decides there.
#[must_use]
pub fn automatic_update_holds(providers: &[ProviderUse]) -> BTreeMap<&'static str, &'static str> {
    let mut holds = BTreeMap::new();
    for (runtime, _) in RUNTIME_PROGRAMS {
        let mut uses = providers
            .iter()
            .filter(|p| runtime_for_driver(&p.driver) == Some(*runtime))
            .peekable();
        if uses.peek().is_none() {
            continue;
        }
        let (mut any_on, mut usable) = (false, false);
        for p in uses {
            any_on |= p.enabled;
            usable |= p.enabled && !p.signed_out;
        }
        if !usable {
            holds.insert(
                *runtime,
                if any_on {
                    "no GOAT provider that runs it is signed in"
                } else {
                    "its GOAT providers are turned off"
                },
            );
        }
    }
    holds
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(driver: &str, enabled: bool, signed_out: bool) -> ProviderUse {
        ProviderUse {
            driver: driver.to_owned(),
            enabled,
            signed_out,
        }
    }

    #[test]
    fn a_runtime_is_held_only_when_every_provider_for_it_is_off_or_signed_out() {
        let holds = automatic_update_holds(&[
            usage("opencode", true, true),
            usage("codex", false, false),
            usage("claudeAgent", true, false),
            usage("pi", false, false),
            usage("pi", true, false),
            usage("grok", false, true),
            usage("someAcp", false, false),
        ]);
        assert_eq!(
            holds.into_iter().collect::<Vec<_>>(),
            vec![
                ("codex", "its GOAT providers are turned off"),
                ("grok", "its GOAT providers are turned off"),
                ("opencode", "no GOAT provider that runs it is signed in"),
            ]
        );
        assert!(automatic_update_holds(&[]).is_empty());
    }
}
